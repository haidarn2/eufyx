package dev.eufyfix.app.ui

import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.animation.core.animateFloat
import androidx.compose.ui.graphics.graphicsLayer
import android.app.Activity
import android.content.pm.ActivityInfo
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.media.StreamPlayer
import dev.eufyfix.core.api.CameraState
import dev.eufyfix.core.api.PtzOp
import dev.eufyfix.core.api.RecordedEvent
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** How long the app may be stopped before streams are dropped (Android cuts LAN access ~5 s into background). */
const val BACKGROUND_GRACE_MS = 3_000L

private val NV_OPTIONS = listOf(1 to "Infrared", 2 to "Spotlight", 0 to "Off") // the eufy app's names and order

@Composable
fun PlayerScreen(
    model: AppModel, sn: String, startTab: String, event: RecordedEvent?, at: Long? = null, record: String? = null, path: String? = null, onClose: () -> Unit,
    onEvents: (sn: String, day: java.time.LocalDate) -> Unit = { _, _ -> },
) {
    val scope = rememberCoroutineScope()
    val ctl = remember(sn) { PlayerController(model, sn, scope) }
    // The stream's state changes several times a second (position, stats). Only the picture's size is read here;
    // the whole state goes to the parts that show the rest, so they recompose and not the whole screen.
    val stState = ctl.player.state.collectAsStateWithLifecycle()
    val vw by remember(stState) { derivedStateOf { stState.value.width } }
    val vh by remember(stState) { derivedStateOf { stState.value.height } }
    val activity = LocalContext.current as? Activity
    val appContext = LocalContext.current
    // Snapshot / record live / save a clip (MediaActions.kt).
    val media = remember(sn) { MediaActions(ctl, appContext) }

    LaunchedEffect(sn) { ctl.open(startTab, event, at, record, path) }
    DisposableEffect(sn) { onDispose { ctl.close() } }
    DisposableEffect(media) { onDispose { media.close() } }
    PlayerEventDialog(model, ctl) // the menu's "Delete this event" confirm (EventActions.kt)
    // A live recording ends when the view leaves live.
    LaunchedEffect(ctl.tab) { if (ctl.tab != "live") media.stopRecording() }
    // A PTZ camera playing live: its presets and their pictures are read now (after the picture, so live isn't
    // slowed), so the pad has them when it opens; the first time, with none saved yet, they take a few seconds.
    val livePicture = ctl.tab == "live" && vw > 0
    LaunchedEffect(livePicture, ctl.device?.hasPtz) { if (livePicture && ctl.device?.hasPtz == true) ctl.loadPresets() }
    // Picture-in-picture on leaving the app while there's a picture (Pip.kt).
    val pipShape = if (vw > 0 && vh > 0) {
        Pip.aspect(vw, LensView.shownHeight(ctl.lens, vw, vh).toInt())
    } else null
    PipRequest(activity, pipShape)
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle, ctl) {
        // A fold/unfold (or a quick trip through the lock screen) stops and restarts the activity within a second
        // or two: keep the stream through that instead of tearing it down and seeking again.
        val main = android.os.Handler(android.os.Looper.getMainLooper())
        val goBackground = Runnable { ctl.onBackground() }
        val obs = androidx.lifecycle.LifecycleEventObserver { _, e ->
            if (e == androidx.lifecycle.Lifecycle.Event.ON_STOP) main.postDelayed(goBackground, BACKGROUND_GRACE_MS)
            else if (e == androidx.lifecycle.Lifecycle.Event.ON_START) { main.removeCallbacks(goBackground); ctl.onForeground() }
        }
        lifecycle.addObserver(obs)
        onDispose { main.removeCallbacks(goBackground); lifecycle.removeObserver(obs) }
    }
    BackHandler(onBack = onClose)
    // Full screen (the header's button): only the picture; a tap shows a way out for a moment, Back leaves too.
    var videoOnly by rememberSaveable(sn) { mutableStateOf(false) }
    var exitShown by remember { mutableStateOf(false) }
    LaunchedEffect(exitShown) { if (exitShown) { delay(2_500); exitShown = false } }
    BackHandler(enabled = videoOnly) { videoOnly = false; exitShown = false }
    // The player is always fullscreen: system bars hidden while it's open (swipe from an edge to peek).
    DisposableEffect(Unit) {
        val w = activity?.window
        val c = w?.let { WindowCompat.getInsetsController(it, it.decorView) }
        c?.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        c?.hide(WindowInsetsCompat.Type.systemBars())
        onDispose { c?.show(WindowInsetsCompat.Type.systemBars()) }
    }

    // The header, the Live controls and the playback strip are always there (one layer over the picture); they
    // step aside only while two fingers are zooming/panning it.
    var pinching by remember { mutableStateOf(false) }
    var stats by remember { mutableStateOf(false) }
    val poke = {}

    val crosshairAt = remember { mutableStateOf<androidx.compose.ui.geometry.Rect?>(null) }
    val wideRect = remember { mutableStateOf<androidx.compose.ui.geometry.Rect?>(null) }
    val pictureRect = remember { mutableStateOf<androidx.compose.ui.geometry.Rect?>(null) }
    val aimPos = remember(sn) { mutableStateOf(androidx.compose.ui.geometry.Offset(0.5f, 0.5f)) }
    val haptics = androidx.compose.ui.platform.LocalHapticFeedback.current
    // Now, ticking each second (read only by the strip): the live edge, how far behind it the picture is.
    val now = remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            now.longValue = System.currentTimeMillis()
            delay(1000 - now.longValue % 1000)
        }
    }
    androidx.compose.runtime.CompositionLocalProvider(LocalCrosshair provides crosshairAt) {
    androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black)) {
        val live = ctl.tab == "live"
        val inPip = Pip.active
        val chrome = !pinching && !inPip && !videoOnly
        val narrow = maxWidth < 560.dp
        val tiny = maxWidth < 420.dp
        val boxH = maxHeight
        val boxW = maxWidth
        // A camera without 24/7: its day's events as a list of clips where there's room for one: under the picture
        // (portrait), beside it on a big landscape screen; elsewhere the timeline strip (with the clips on it) does.
        val list = !ctl.timelineView
        val headerH = WindowInsets.displayCutout.asPaddingValues().calculateTopPadding() + 64.dp
        val minPanel = 300.dp
        // The Events button shows / hides the day's events: as that panel (cameras without 24/7), else as a drawer
        // (beside the picture on a wide screen, over it on a phone).
        var eventsOpen by rememberSaveable(sn) { mutableStateOf(list) }
        val below = list && eventsOpen && !inPip && !videoOnly && boxH - headerH - boxW * (9f / 16f) >= minPanel
        val side = list && eventsOpen && !inPip && !videoOnly && !below && boxW >= 1000.dp
        val drawer = eventsOpen && !inPip && !videoOnly && !below && !side
        val drawerBeside = drawer && boxW >= 700.dp
        val shownH = LensView.shownHeight(ctl.lens, vw, vh)
        val aspect = if (vw > 0 && vh > 0) (shownH / vw).coerceIn(0.4f, 1.2f) else 9f / 16f
        val videoH = minOf(boxW * aspect, boxH - headerH - minPanel)
        // The picture is fitted and centred: what's left under it. When that holds the strip with its transport on
        // a row of its own (~170 dp), use it, so the timeline gets the full width without covering the picture
        // (e.g. the S4's two lenses stacked in portrait).
        val pictureH = if (vw > 0 && vh > 0) minOf(boxH, boxW * (shownH / vw)) else boxW * 9f / 16f
        val roomyStrip = (boxH - pictureH) / 2 >= 170.dp
        val panelH = boxH - headerH - videoH
        val density = androidx.compose.ui.platform.LocalDensity.current
        var stripH by remember { mutableStateOf(0.dp) }
        // Over the picture the timeline is taller only into the empty band under a fitted picture, never over it:
        // the room left there once the strip at its usual size is taken off (the strip as measured, less what was
        // added when it was measured), up to TIMELINE_EXTRA.
        var stripBase by remember { mutableStateOf(0.dp) }
        val spareUnder = ((boxH - pictureH) / 2).coerceAtLeast(0.dp)
        val overExtra = if (stripBase > 0.dp) (spareUnder - stripBase).coerceIn(0.dp, TIMELINE_EXTRA) else 0.dp

        Row(Modifier.fillMaxSize()) {
            Box(Modifier.weight(1f).fillMaxHeight()) {
                Box(if (below) Modifier.padding(top = headerH).fillMaxWidth().height(videoH) else Modifier.fillMaxSize()) {
                    // Aiming needs the wide lens on screen (stacked, wide alone, or the main picture of PiP): LensView.
                    // (Go-anywhere is the S4's: its aim table is measured on it.)
                    val canAim = live && ctl.device?.hasPtz == true && ctl.dualLens && LensView.wideVisible(ctl.lens, vw, vh)
                    fun aimableAt(p: androidx.compose.ui.geometry.Offset, r: androidx.compose.ui.geometry.Rect) =
                        r.contains(p) && LensView.aimable(ctl.lens, vw, vh, (p.x - r.left) / r.width, (p.y - r.top) / r.height)
                    // Double-tap either side to skip 10 s: in 24/7 playback (live has nothing ahead, clips can't seek).
                    val canSkip = !live && ctl.mode == "cont"
                    val skipScope = androidx.compose.runtime.rememberCoroutineScope()
                    val tapSkip = remember(sn) { TapSkip { s -> ctl.skip(s) } }
                    VideoSurface(
                        ctl.player, vw, vh, ctl.lens, Modifier.fillMaxSize(), onTwoFinger = { pinching = it },
                        wideRect = wideRect,
                        pictureRect = pictureRect,
                        onDoubleTap = if (!canSkip) null else { p, w -> tapSkip.tap(if (p.x < w / 2) -1 else 1, skipScope) },
                        onTap = { p, w ->
                            if (videoOnly) {
                                exitShown = true
                                return@VideoSurface
                            }
                            // Live on a PTZ camera: a tap on the wide lens puts the crosshair there and aims.
                            val r = wideRect.value
                            if (canAim && ctl.crosshair != CrosshairStyle.OFF && r != null && aimableAt(p, r)) {
                                haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.TextHandleMove)
                                aimPos.value = androidx.compose.ui.geometry.Offset((p.x - r.left) / r.width, (p.y - r.top) / r.height)
                                ctl.aimAt(aimPos.value.x, aimPos.value.y)
                                return@VideoSurface
                            }
                            // A further tap while a skip is adding up counts too (like a video app's).
                            val dir = if (p.x < w / 2) -1 else 1
                            if (canSkip && tapSkip.active(dir)) tapSkip.tap(dir, skipScope)
                        },
                        onLongPress = { p ->
                            // Long-press on the wide lens: put the crosshair there and aim.
                            val r = wideRect.value
                            if (canAim && ctl.crosshair != CrosshairStyle.OFF && r != null && aimableAt(p, r)) {
                                haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                                aimPos.value = androidx.compose.ui.geometry.Offset((p.x - r.left) / r.width, (p.y - r.top) / r.height)
                                ctl.aimAt(aimPos.value.x, aimPos.value.y)
                            }
                        },
                    )
                    val wr = wideRect.value
                    if (canAim && chrome && wr != null) AimCrosshair(wr, aimPos, ctl.crosshair, ctl.aimSent) { p -> ctl.aimAt(p.x, p.y) }
                    else androidx.compose.runtime.SideEffect { crosshairAt.value = null }
                    TapSkipRipple(tapSkip, Modifier.fillMaxSize())
                    StatusOverlay(stState, ctl, Modifier.align(Alignment.Center))
                    if (below || side) Hint(ctl, Modifier.align(Alignment.BottomCenter).padding(bottom = 12.dp))
                }
                if (below) Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(panelH).background(C.bg)) {
                    PlayerStrip(ctl, stState, now, roomy = false, wide = !narrow, panel = true, timelineExtra = TIMELINE_EXTRA, modifier = Modifier.padding(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 4.dp))
                    Box(Modifier.fillMaxWidth().height(1.dp).background(C.line))
                    EventsHeader(ctl, onSeeAll = { onEvents(sn, ctl.day) }, onClose = { eventsOpen = false })
                    ClipList(ctl, stState, Modifier.weight(1f).fillMaxWidth())
                }
                if (chrome) {
                    Row(
                        Modifier.align(Alignment.TopStart).fillMaxWidth()
                            .clearOfCutout().padding(top = 6.dp).height(52.dp).padding(horizontal = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        // One see-through pill in two halves: back + the camera's name, then how it's reached (tap: stats).
                        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                            Row(
                                Modifier.weight(1f, fill = false).fadeUnderCrosshair().height(40.dp).clip(RoundedCornerShape(20.dp)).background(Color(0x59000000))
                                    .border(1.dp, Color(0x33FFFFFF), RoundedCornerShape(20.dp)),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Row(
                                    Modifier.weight(1f, fill = false).fillMaxHeight().clickable(onClick = onClose)
                                        .padding(start = 10.dp, end = if (ctl.route == null) 14.dp else 12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Icon(Ic.back, "Back", tint = Color.White, modifier = Modifier.size(20.dp))
                                    Spacer(Modifier.width(8.dp))
                                    Text(ctl.device?.name ?: sn, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, color = Color.White, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                                RouteHalf(ctl.route, Modifier.clickable { stats = !stats }, iconOnly = tiny)
                            }
                            Spacer(Modifier.width(8.dp))
                        }
                        // Full screen: just the picture.
                        Box(
                            Modifier.fadeUnderCrosshair().size(40.dp).clip(CircleShape).background(Color(0x59000000)).border(1.dp, Color(0x33FFFFFF), CircleShape)
                                .clickable(onClickLabel = "Full screen") { videoOnly = true },
                            contentAlignment = Alignment.Center,
                        ) { Icon(Ic.expand, "Full screen", tint = Color.White, modifier = Modifier.size(18.dp)) }
                        Spacer(Modifier.width(6.dp))
                        // Live and the recordings are this one view; beside it, the Events page (this camera, this day).
                        Box(Modifier.fadeUnderCrosshair()) { PlayerTabs(playerActions(), selected = if (eventsOpen) "events" else "", narrow = tiny) { eventsOpen = !eventsOpen } }
                        Spacer(Modifier.width(2.dp))
                        Box(Modifier.fadeUnderCrosshair()) { MoreMenu(ctl, stState, onAny = poke, media = media, pip = if (Pip.supported(activity)) ({ Pip.enter(activity) }) else null) }
                    }
                }
                if (videoOnly && exitShown) Box(
                    Modifier.align(Alignment.TopEnd).clearOfCutout().padding(top = 12.dp, end = 12.dp).size(44.dp).clip(CircleShape)
                        .background(Color(0x59000000)).border(1.dp, Color(0x33FFFFFF), CircleShape)
                        .clickable(onClickLabel = "Leave full screen") { videoOnly = false; exitShown = false },
                    contentAlignment = Alignment.Center,
                ) { Icon(Ic.collapse, "Leave full screen", tint = Color.White, modifier = Modifier.size(20.dp)) }
                if (stats && chrome) StatsPanel(
                    ctl, stState,
                    Modifier.align(Alignment.TopStart).clearOfCutout().padding(start = 6.dp, top = 64.dp)
                        .width(minOf(320.dp, boxW - 12.dp)).heightIn(max = (boxH - 64.dp - (if (below) panelH else if (side) 0.dp else stripH) - 12.dp).coerceAtLeast(120.dp)),
                ) { stats = false }
                if (chrome) RecordingPill(media, Modifier.align(Alignment.TopEnd).clearOfCutout().padding(top = 64.dp, end = 10.dp))
                if (!inPip && !videoOnly) ctl.message?.let {
                    Text(it, color = Color.White, fontSize = 13.sp, modifier = Modifier.align(Alignment.TopCenter).padding(top = 72.dp).fadeUnderCrosshair()
                        .background(Color(0x99000000), RoundedCornerShape(8.dp)).padding(horizontal = 10.dp, vertical = 6.dp))
                }
                if (chrome && !below && !side) PlayerStrip(
                    ctl, stState, now, roomy = roomyStrip, wide = !narrow, timelineExtra = overExtra,
                    modifier = Modifier.align(Alignment.BottomCenter).fillMaxWidth()
                        .onSizeChanged { stripH = with(density) { it.height.toDp() }; stripBase = stripH - overExtra }
                        .background(androidx.compose.ui.graphics.Brush.verticalGradient(listOf(Color.Transparent, Color(0xC0000000))))
                        .clearOfCutout().padding(start = 8.dp, end = 8.dp, top = 18.dp, bottom = 10.dp),
                )
                if (live && chrome && ctl.device?.hasPtz == true) {
                    // Folded into one button to start with (tap it to open the pad), sitting just above the strip (or
                    // the clip list).
                    var ptzOpen by rememberSaveable { mutableStateOf(false) }
                    // Its right edge just inside the picture's (not the screen's: unfolded, the picture is narrower),
                    // above the timeline strip / clip panel.
                    val density = androidx.compose.ui.platform.LocalDensity.current
                    val pr = pictureRect.value
                    val gapRight = with(density) { pr?.let { (boxW.toPx() - it.right).coerceAtLeast(0f).toDp() } ?: 0.dp }
                    val lift = if (below) panelH else if (side) 0.dp else stripH
                    // The PTZ lens's zoom rides above the joystick (or the pad), map-style, whenever that lens is in view.
                    // (A one-lens pan/tilt camera's picture is all PTZ lens.)
                    val zoomable = if (ctl.dualLens || LensView.stacked(vw, vh)) LensView.ptzVisible(ctl.lens, vw, vh) else ctl.device?.hasPtz == true && vw > 0
                    Column(
                        Modifier.align(Alignment.BottomEnd).padding(bottom = lift).clearOfCutout()
                            .padding(end = gapRight + 10.dp, bottom = 4.dp).fadeUnderCrosshair(),
                        horizontalAlignment = Alignment.End,
                    ) {
                        if (zoomable) {
                            PtzZoomRail(ctl, Modifier.padding(end = 4.dp))
                            Spacer(Modifier.height(10.dp))
                        }
                        androidx.compose.animation.AnimatedContent(
                            ptzOpen, label = "ptz",
                            transitionSpec = {
                                (androidx.compose.animation.fadeIn() + androidx.compose.animation.scaleIn(initialScale = 0.85f, transformOrigin = androidx.compose.ui.graphics.TransformOrigin(1f, 1f))) togetherWith
                                    (androidx.compose.animation.fadeOut() + androidx.compose.animation.scaleOut(targetScale = 0.85f, transformOrigin = androidx.compose.ui.graphics.TransformOrigin(1f, 1f)))
                            },
                            contentAlignment = Alignment.BottomEnd,
                        ) { open ->
                            if (open) Box(
                                Modifier.clip(RoundedCornerShape(16.dp)).background(Color(0x40000000))
                                    .border(1.dp, Color(0x33FFFFFF), RoundedCornerShape(16.dp)).padding(horizontal = 10.dp),
                            ) {
                                PtzPad(ctl)
                                Box(
                                    Modifier.align(Alignment.TopEnd).padding(top = 4.dp).size(32.dp).clip(CircleShape).clickable { ptzOpen = false },
                                    contentAlignment = Alignment.Center,
                                ) { Icon(Ic.close, "Hide pan and tilt", tint = Color(0xB3FFFFFF), modifier = Modifier.size(14.dp)) }
                            } else Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                Box(
                                    Modifier.size(52.dp).clip(CircleShape).background(Color(0x40000000)).border(1.dp, Color(0x33FFFFFF), CircleShape)
                                        .clickable { ptzOpen = true },
                                    contentAlignment = Alignment.Center,
                                ) { Icon(Ic.joystick, "Pan and tilt", tint = Color.White, modifier = Modifier.size(26.dp)) }
                                // Turned away from home (from here): one tap takes it back.
                                if (ctl.ptzAway) {
                                    Spacer(Modifier.height(10.dp))
                                    Box(
                                        Modifier.size(44.dp).clip(CircleShape).background(Color(0x40000000)).border(1.dp, Color(0x33FFFFFF), CircleShape)
                                            .clickable { ctl.goToPreset(null) },
                                        contentAlignment = Alignment.Center,
                                    ) { Icon(Ic.home, "Back to home position", tint = Color.White, modifier = Modifier.size(22.dp)) }
                                }
                            }
                        }
                    }
                }
            }
            if (side) Column(Modifier.width(360.dp).fillMaxHeight().background(C.bg).clearOfCutout()) {
                PlayerStrip(ctl, stState, now, roomy = false, wide = false, panel = true, timelineExtra = TIMELINE_EXTRA, modifier = Modifier.padding(start = 8.dp, end = 8.dp, top = 12.dp, bottom = 4.dp))
                Box(Modifier.fillMaxWidth().height(1.dp).background(C.line))
                EventsHeader(ctl, onSeeAll = { onEvents(sn, ctl.day) }, onClose = { eventsOpen = false })
                ClipList(ctl, stState, Modifier.weight(1f).fillMaxWidth())
            }
            if (drawerBeside) Column(Modifier.width(340.dp).fillMaxHeight().background(C.bg).clearOfCutout().padding(top = 6.dp)) {
                EventsHeader(ctl, onSeeAll = { onEvents(sn, ctl.day) }, onClose = { eventsOpen = false })
                ClipList(ctl, stState, Modifier.weight(1f).fillMaxWidth())
            }
        }
        // A phone: the drawer over the picture's right side (the picture keeps playing beside it).
        if (drawer && !drawerBeside) Column(
            Modifier.align(Alignment.TopEnd).fillMaxHeight().width(minOf(340.dp, boxW * 0.86f))
                .background(C.bg.copy(alpha = 0.97f)).clearOfCutout().padding(top = 6.dp),
        ) {
            EventsHeader(ctl, onSeeAll = { onEvents(sn, ctl.day) }, onClose = { eventsOpen = false })
            // Over the picture: picking an event closes it, so the clip isn't hidden behind the list.
            ClipList(ctl, stState, Modifier.weight(1f).fillMaxWidth(), onPicked = { eventsOpen = false })
        }
    }
    }
}

/**
 * Over the picture's foot (or atop the clip list): LIVE, or how far behind live the picture is (tap to go live);
 * the clock and the day; the transport while behind live; and the timeline, whose right end is live.
 */
@Composable
private fun PlayerStrip(
    ctl: PlayerController, stState: androidx.compose.runtime.State<StreamPlayer.State>, now: androidx.compose.runtime.State<Long>, roomy: Boolean, wide: Boolean, modifier: Modifier,
    /** Atop the clip list (anchored at its top): nothing may appear above the timeline, or it would move under a finger. */
    panel: Boolean = false,
    /** How much taller than usual the timeline is (see [TIMELINE_EXTRA]). */
    timelineExtra: androidx.compose.ui.unit.Dp = 0.dp,
) {
    val st by stState
    val live = ctl.tab == "live"
    val nowMs = now.value
    val clipStyle = ctl.mode == "clip" || (ctl.mode == null && !ctl.timelineView)
    val speed = !live && ctl.mode != "clip" && ctl.timelineView
    val inlineTransport = wide && !roomy
    Column(modifier) {
        // A passing note (e.g. why it went live rather than to a time not saved yet), centred over the strip.
        if (!panel) Hint(ctl, Modifier.align(Alignment.CenterHorizontally).padding(bottom = 8.dp))
        // Clock and day at the left, LIVE at the right (the same inset from either edge), the transport (when it
        // shares the row) centred between them: the two sides take equal shares of what's left.
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    if (live) clock12(ctl.nowSec(nowMs).coerceIn(0, DAY - 1), seconds = true) else playClock(ctl, st),
                    color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1,
                )
                Spacer(Modifier.width(6.dp))
                SmallIcon(Ic.left, "Previous day", small = true) { ctl.setDay(ctl.day.minusDays(1), auto = "latest") }
                Text(dayLabel(ctl.day), color = Color(0xCCFFFFFF), fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                if (!ctl.isToday()) SmallIcon(Ic.right, "Next day", small = true) {
                    val next = ctl.day.plusDays(1)
                    // Back to today: its right end, live.
                    if (next == dev.eufyfix.core.api.HomeTime.today() && ctl.canLive) ctl.goLive() else ctl.setDay(next, auto = "latest")
                }
                if (ctl.loading) CircularProgressIndicator(Modifier.padding(start = 8.dp).size(12.dp), strokeWidth = 2.dp, color = Color.White)
            }
            if (inlineTransport && !live) Transport(ctl, st, clipStyle, big = false)
            // With the transport between them the two sides share the rest equally (so it's centred); without it,
            // the day's name comes first and the pill just takes what it needs.
            Row(
                if (inlineTransport && !live) Modifier.weight(1f) else Modifier.padding(start = 6.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.End,
            ) {
                if (inlineTransport && speed) SpeedChip(ctl, Modifier.padding(end = 8.dp))
                LivePill(ctl, st, nowMs)
            }
        }
        val ownRow: @Composable () -> Unit = {
            // Transport centred on a row of its own (the speed at its end).
            Box(Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 2.dp)) {
                Row(Modifier.align(Alignment.Center), verticalAlignment = Alignment.CenterVertically) { Transport(ctl, st, clipStyle, big = roomy) }
                if (speed) SpeedChip(ctl, Modifier.align(Alignment.CenterEnd))
            }
        }
        // Over the picture the strip grows upwards (the timeline stays put at the foot); atop a panel, downwards.
        if (!live && !inlineTransport && !panel) ownRow()
        ThinTimeline(ctl, st, nowMs, timelineExtra)
        if (!live && !inlineTransport && panel) ownRow()
    }
}

/** [PlayerController.hint], fading in and out. */
@Composable
private fun Hint(ctl: PlayerController, modifier: Modifier) {
    androidx.compose.animation.AnimatedVisibility(
        ctl.hint != null, modifier,
        enter = androidx.compose.animation.fadeIn() + androidx.compose.animation.expandVertically(),
        exit = androidx.compose.animation.fadeOut() + androidx.compose.animation.shrinkVertically(),
    ) {
        var last by remember { mutableStateOf("") }
        ctl.hint?.let { last = it }
        HintPill(last, Modifier)
    }
}

/** Previous / play-pause / next (skipping 10 s is a double-tap on either side of the picture). */
@Composable
private fun Transport(ctl: PlayerController, st: StreamPlayer.State, clipStyle: Boolean, big: Boolean) {
    val gap = if (big) 14.dp else 2.dp
    val ended = ctl.mode == "clip" && (st.phase == StreamPlayer.Phase.ENDED || st.phase == StreamPlayer.Phase.ERROR)
    SmallIcon(Ic.prevClip, if (clipStyle) "Previous clip" else "Previous event", small = true) { ctl.nextEvent(false) }
    Spacer(Modifier.width(gap))
    val size = if (big) 46.dp else 38.dp
    Box(
        Modifier.size(size).clip(CircleShape).background(Color.White).clickable { if (clipStyle) ctl.clipPlayPause() else ctl.togglePlay() },
        contentAlignment = Alignment.Center,
    ) {
        Icon(if (ctl.paused || ctl.mode == null || ended) Ic.play else Ic.pause, "Play or pause", tint = Color(0xFF111111), modifier = Modifier.size(if (big) 20.dp else 18.dp))
    }
    Spacer(Modifier.width(gap))
    SmallIcon(Ic.nextClip, if (clipStyle) "Next clip" else "Next event", small = true) { ctl.nextEvent(true) }
}

@Composable
private fun SpeedChip(ctl: PlayerController, modifier: Modifier = Modifier) {
    val speeds = listOf(1, 2, 4, 8, 16)
    Text(
        "${ctl.speed}×", color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 12.sp,
        modifier = modifier.clip(RoundedCornerShape(50)).background(Color(0x55FFFFFF))
            .clickable { ctl.changeSpeed(speeds[(speeds.indexOf(ctl.speed) + 1) % speeds.size]) }
            .padding(horizontal = 12.dp, vertical = 7.dp),
    )
}

/**
 * Where the picture is relative to live: a red LIVE pill at the live edge (its dot pulsing while live is on its way;
 * tap to try again if it failed); behind it, "2 min behind · Go live" (tap to go live). Nothing while live can't be
 * shown (the camera is off).
 */
@Composable
private fun LivePill(ctl: PlayerController, st: StreamPlayer.State, nowMs: Long) {
    if (!ctl.canLive) return
    val shape = RoundedCornerShape(50)
    if (ctl.tab == "live") {
        Row(
            Modifier.clip(shape).background(LIVE_RED).clickable { ctl.goLive() }.padding(horizontal = 10.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (ctl.pending == "live") PulsingDot() else Box(Modifier.size(7.dp).background(Color.White, CircleShape))
            Spacer(Modifier.width(5.dp))
            Text("LIVE", color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.Bold, letterSpacing = 0.6.sp, maxLines = 1)
        }
    } else {
        val behind = ctl.behindSec(st, nowMs)
        Row(
            Modifier.clip(shape).background(Color(0x33FFFFFF)).border(1.dp, Color(0x40FFFFFF), shape).clickable { ctl.goLive() }
                .padding(horizontal = 10.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(listOfNotNull(behind?.let(::behindLabel), "Go live").joinToString(" · "), color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
            Spacer(Modifier.width(5.dp))
            Icon(Ic.fastForward, null, tint = Color.White, modifier = Modifier.size(14.dp))
        }
    }
}

@Composable
private fun PulsingDot() {
    val t = androidx.compose.animation.core.rememberInfiniteTransition(label = "live")
    val a by t.animateFloat(
        0.3f, 1f,
        androidx.compose.animation.core.infiniteRepeatable(androidx.compose.animation.core.tween(650), androidx.compose.animation.core.RepeatMode.Reverse),
        label = "dot",
    )
    Box(Modifier.size(7.dp).graphicsLayer { alpha = a }.background(Color.White, CircleShape))
}

/** "45 s behind", "2 min behind", "1 h 5 min behind". */
private fun behindLabel(s: Int): String = when {
    s < 60 -> "$s s behind"
    s < 3600 -> "${s / 60} min behind"
    else -> (s / 3600).let { h -> ((s % 3600) / 60).let { m -> if (m == 0) "$h h behind" else "$h h $m min behind" } }
}

/** A passing note over the strip: about the stretch still being saved (with its hatching), or about live. */
@Composable
private fun HintPill(text: String, modifier: Modifier) {
    val shape = RoundedCornerShape(50)
    Row(
        modifier.clip(shape).background(Color(0xE015181E)).border(1.dp, Color(0x33FFFFFF), shape).padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (text.startsWith("Still")) androidx.compose.foundation.Canvas(Modifier.size(12.dp).clip(RoundedCornerShape(3.dp))) {
            drawRect(C.accent.copy(alpha = 0.18f))
            var gx = -size.height
            while (gx < size.width) {
                drawLine(C.accent.copy(alpha = 0.8f), androidx.compose.ui.geometry.Offset(gx, size.height), androidx.compose.ui.geometry.Offset(gx + size.height, 0f), 1.2.dp.toPx())
                gx += 4.dp.toPx()
            }
        } else Box(Modifier.size(7.dp).background(LIVE_RED, CircleShape))
        Spacer(Modifier.width(8.dp))
        Text(text, color = Color(0xE6FFFFFF), fontSize = 12.5.sp, maxLines = 1)
    }
}

/**
 * The camera's tabs at the top of the player (the same names and icons as its home card's buttons, see
 * playerActions): icons, see-through. Narrow: only the chosen one is labelled.
 */
@Composable
private fun PlayerTabs(tabs: List<CameraAction>, selected: String, narrow: Boolean, onSelect: (String) -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(12.dp)).background(Color(0x59000000)).border(1.dp, Color(0x33FFFFFF), RoundedCornerShape(12.dp)).padding(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (t in tabs) {
            val value = t.tab
            val label = t.label
            val icon = t.icon
            val on = value == selected
            Row(
                Modifier.clip(RoundedCornerShape(9.dp)).background(if (on) C.accent.copy(alpha = 0.8f) else Color.Transparent)
                    .clickable { onSelect(value) }.padding(horizontal = 10.dp, vertical = 7.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(icon, label, tint = if (on) Color.White else Color(0xD9FFFFFF), modifier = Modifier.size(16.dp))
                if (on || !narrow) {
                    Spacer(Modifier.width(6.dp))
                    Text(label, color = if (on) Color.White else Color(0xD9FFFFFF), fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
                }
            }
        }
    }
}

/**
 * Local (same network as the HomeBase) or Remote (over the internet; "Relay" when through a eufy relay): the right
 * half of the player's top pill, filled with its colour and parted from the name by a line of it.
 */
@Composable
private fun RouteHalf(route: String?, modifier: Modifier = Modifier, iconOnly: Boolean = false) {
    if (route == null) return
    val local = route == "local"
    val label = when (route) { "local" -> "Local"; "relay" -> "Relay"; else -> "Remote" }
    // Local (straight to the HomeBase on this network): neon green. Over the internet: neon blue.
    val tint = if (local) Color(0xFF39FF88) else Color(0xFF3DC8FF)
    Box(Modifier.width(1.dp).fillMaxHeight().background(tint.copy(alpha = 0.45f)))
    Row(
        modifier.fillMaxHeight().background(tint.copy(alpha = 0.18f))
            .padding(start = if (iconOnly) 9.dp else 10.dp, end = if (iconOnly) 11.dp else 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(if (local) Ic.home else Ic.globe, label, tint = tint, modifier = Modifier.size(18.dp))
        if (!iconOnly) {
            Spacer(Modifier.width(5.dp))
            Text(label, color = tint, fontSize = 13.sp, fontWeight = FontWeight.Bold)
        }
    }
}

/**
 * Connection and stream numbers, live: how the HomeBase is reached, round trip, packets, and the stream's data
 * rate, buffer and frame rate, with the last minute of each as a graph. Opened by tapping the connection badge.
 */
@Composable
private fun StatsPanel(ctl: PlayerController, stState: androidx.compose.runtime.State<StreamPlayer.State>, modifier: Modifier, onClose: () -> Unit) {
    val st by stState
    val n = 120 // samples kept: one per 0.5 s = the last minute
    val rate = remember { FloatArray(n) } // kbit/s
    val buffer = remember { FloatArray(n) } // ms
    val fps = remember { FloatArray(n) }
    val audioQ = remember { FloatArray(n) } // ms of sound queued
    var count by remember { mutableIntStateOf(0) } // samples taken (also triggers redraws)
    var link by remember { mutableStateOf<dev.eufyfix.core.api.LinkStats?>(null) }
    var kbps by remember { mutableFloatStateOf(0f) }
    val latest by androidx.compose.runtime.rememberUpdatedState(st)
    LaunchedEffect(Unit) {
        // Data rate over a rolling 2 s (the stream comes in bursts: a big keyframe about every second).
        val window = ArrayDeque<Pair<Long, Long>>() // (time ns, bytes so far)
        window.addLast(System.nanoTime() to ctl.player.rxBytes.get())
        while (true) {
            delay(500)
            val now = System.nanoTime()
            val b = ctl.player.rxBytes.get()
            window.addLast(now to b)
            while (window.size > 5) window.removeFirst()
            val (t0, b0) = window.first()
            kbps = if (now > t0) ((b - b0) * 8f / 1000f) / ((now - t0) / 1e9f) else 0f
            link = runCatching { ctl.model.backend.linkStats(ctl.sn) }.getOrNull()
            val i = count % n
            rate[i] = kbps; buffer[i] = latest.jitterMs.toFloat(); fps[i] = latest.fps.toFloat()
            audioQ[i] = (ctl.player.audioStats?.queueMs ?: 0).toFloat()
            count++
        }
    }
    val l = link
    val route = l?.route ?: ctl.route
    val (pathLabel, tint) = when (route) {
        "local" -> "Local network (straight to the HomeBase)" to Color(0xFF39FF88)
        "remote" -> "Internet, direct to the HomeBase" to Color(0xFF3DC8FF)
        "relay" -> "Internet, through a eufy relay" to Color(0xFF3DC8FF)
        else -> "Not connected" to Color(0xFF8A92A3)
    }
    Column(
        modifier.clip(RoundedCornerShape(16.dp)).background(Color(0xC0101318))
            .border(1.dp, Color(0x33FFFFFF), RoundedCornerShape(16.dp)).verticalScroll(rememberScrollState()).padding(14.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Connection", color = Color.White, fontWeight = FontWeight.Bold, fontSize = 15.sp, modifier = Modifier.weight(1f))
            Box(Modifier.size(36.dp).clip(CircleShape).clickable(onClick = onClose), contentAlignment = Alignment.Center) {
                Icon(Ic.close, "Close", tint = Color(0xB3FFFFFF), modifier = Modifier.size(16.dp))
            }
        }
        Text(pathLabel, color = tint, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 2.dp, bottom = 8.dp))
        fun mb(bytes: Long) = if (bytes >= 1_000_000) "%.1f MB".format(bytes / 1e6) else "%.0f KB".format(bytes / 1e3)
        StatLine("Round trip", l?.rttMs?.let { "$it ms" } ?: "—")
        StatLine("Packets", if (l == null) "—" else "${l.datagrams} · ${mb(l.bytes)}" + (if (l.gaps > 0) " · ${l.gaps} lost" else ""))
        StatLine("Sessions", l?.sessions?.toString() ?: "—")
        StatLine("Video", if (st.width > 0) "${st.width}×${st.height} · ${"%.0f".format(st.fps)} fps" else "—")
        StatLine("Decoder", st.decoder.ifEmpty { "—" })
        StatLine("First frame", if (st.firstFrameMs > 0) "${st.firstFrameMs} ms" else "—")
        StatLine("Dropped frames", st.dropped.toString())
        // Read on each redraw of the panel (it redraws every half second with the graphs).
        val stalls = ctl.player.stalls
        StatLine(
            "Stalls",
            if (stalls == 0) "none" else "$stalls · longest ${"%.1f".format(ctl.player.longestStallMs / 1000.0)} s · last ${
                ((System.currentTimeMillis() - ctl.player.lastStallAtMs) / 1000).let { if (it < 90) "${it} s ago" else "${it / 60} min ago" }
            }",
        )
        if (ctl.recoveries > 0) StatLine("Reconnected", "${ctl.recoveries}× after video stopped")
        val quiet = ctl.player.lastVideoNs.takeIf { it != 0L }?.let { (System.nanoTime() - it) / 1_000_000 } ?: 0
        if (quiet > 1000) StatLine("No video for", "${"%.1f".format(quiet / 1000.0)} s")
        Spacer(Modifier.height(8.dp))
        Graph("Data rate", if (kbps >= 1000) "%.1f Mbit/s".format(kbps / 1000) else "%.0f kbit/s".format(kbps), rate, count, Color(0xFF3DC8FF))
        Graph("Buffer", "${st.jitterMs} ms", buffer, count, Color(0xFF39FF88))
        Graph("Frame rate", "%.0f fps".format(st.fps), fps, count, Color(0xFFFFC145))
        val au = ctl.player.audioStats
        if (au != null) {
            Text("Audio", color = Color.White, fontWeight = FontWeight.Bold, fontSize = 13.sp, modifier = Modifier.padding(top = 10.dp, bottom = 2.dp))
            val codecName = when {
                au.codec == "eld" -> "AAC-ELD"
                au.codec.count { it == '/' } == 2 -> "AAC"
                else -> au.codec.uppercase()
            }
            StatLine("Format", "$codecName · ${au.rate / 1000.0} kHz · ${if (au.channels >= 2) "stereo" else "mono"}${if (au.muted) " · muted" else ""}")
            StatLine("Queue", "${au.queueMs} ms (aim ${au.levelMs} ms)" + if (au.speed != 1f) " · playing at ${"%.0f".format(au.speed * 100)}%" else "")
            StatLine(
                "Glitches",
                if (au.underruns == 0 && au.dropped == 0L && au.rebuffers == 0L) "none"
                else listOfNotNull(
                    if (au.underruns > 0) "${au.underruns} ran dry" else null,
                    if (au.rebuffers > 0) "${au.rebuffers} restarts" else null,
                    if (au.dropped > 0) "${au.dropped} frames dropped" else null,
                ).joinToString(" · "),
            )
            Graph("Sound queued", "${au.queueMs} ms", audioQ, count, Color(0xFFB98CFF))
        }
    }
}

@Composable
private fun StatLine(label: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(vertical = 1.5.dp)) {
        Text(label, color = Color(0x99FFFFFF), fontSize = 12.sp, modifier = Modifier.width(110.dp))
        Text(value, color = Color.White, fontSize = 12.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

/** A sparkline of a ring buffer (`count` samples taken so far, newest at the right), scaled to its own peak. */
@Composable
private fun Graph(label: String, value: String, data: FloatArray, count: Int, color: Color) {
    Column(Modifier.padding(top = 6.dp)) {
        Row {
            Text(label, color = Color(0x99FFFFFF), fontSize = 11.sp, modifier = Modifier.weight(1f))
            Text(value, color = color, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
        }
        androidx.compose.foundation.Canvas(Modifier.fillMaxWidth().height(36.dp).padding(top = 3.dp)) {
            val n = data.size
            val shown = minOf(count, n)
            drawRect(Color(0x14FFFFFF))
            if (shown < 2) return@Canvas
            var peak = 0f
            for (k in 0 until shown) peak = maxOf(peak, data[(count - shown + k) % n])
            if (peak <= 0f) peak = 1f
            val dx = size.width / (n - 1)
            val path = androidx.compose.ui.graphics.Path()
            val fill = androidx.compose.ui.graphics.Path()
            for (k in 0 until shown) {
                val v = data[(count - shown + k) % n]
                val x = size.width - (shown - 1 - k) * dx
                val y = size.height - (v / peak) * (size.height - 2f)
                if (k == 0) { path.moveTo(x, y); fill.moveTo(x, size.height); fill.lineTo(x, y) } else { path.lineTo(x, y); fill.lineTo(x, y) }
            }
            fill.lineTo(size.width, size.height)
            fill.close()
            drawPath(fill, color.copy(alpha = 0.18f))
            drawPath(path, color, style = androidx.compose.ui.graphics.drawscope.Stroke(width = 1.5.dp.toPx()))
        }
    }
}

/**
 * Double-tap skipping, like a video app's: double-tap the left or right side of the picture to go back or forward
 * 10 s; each further tap on that side while it's showing adds 10 s more. One seek goes out once the taps stop.
 * The side shows a soft ripple with chevrons and the running total.
 */
class TapSkip(private val onSkip: (Int) -> Unit) {
    /** The side being skipped (-1 back, 1 forward, 0 none), the total so far, and a counter that bumps per tap. */
    var side by mutableStateOf(0)
        private set
    var total by mutableStateOf(0)
        private set
    var taps by mutableStateOf(0)
        private set
    private var lastAt = 0L
    private var job: kotlinx.coroutines.Job? = null

    /** Still adding up taps (a single tap on the same side counts too). */
    fun active(dir: Int) = side == dir && android.os.SystemClock.uptimeMillis() - lastAt < WINDOW_MS

    fun tap(dir: Int, scope: kotlinx.coroutines.CoroutineScope) {
        if (side != dir) { flush(); total = 0 }
        side = dir
        total += 10 * dir
        taps++
        lastAt = android.os.SystemClock.uptimeMillis()
        job?.cancel()
        job = scope.launch {
            delay(WINDOW_MS)
            flush()
            delay(250) // let the ripple finish fading
            side = 0
        }
    }

    private fun flush() {
        val t = total
        total = 0
        if (t != 0) onSkip(t)
    }

    companion object { const val WINDOW_MS = 650L }
}

@Composable
private fun TapSkipRipple(skip: TapSkip, modifier: Modifier) {
    val dir = skip.side
    var shown by remember { mutableStateOf(0) }
    var label by remember { mutableStateOf(0) }
    if (dir != 0) { shown = dir; if (skip.total != 0) label = kotlin.math.abs(skip.total) }
    val alpha by androidx.compose.animation.core.animateFloatAsState(if (dir != 0) 1f else 0f, androidx.compose.animation.core.tween(if (dir != 0) 120 else 260), label = "skip")
    if (shown == 0 || alpha == 0f && dir == 0) return
    // A pulse per tap.
    val pulse = remember { androidx.compose.animation.core.Animatable(1f) }
    LaunchedEffect(skip.taps) { if (skip.taps > 0) { pulse.snapTo(0f); pulse.animateTo(1f, androidx.compose.animation.core.tween(420)) } }
    androidx.compose.foundation.layout.BoxWithConstraints(modifier.graphicsLayer { this.alpha = alpha }) {
        val w = maxWidth * 0.38f
        Box(
            Modifier.align(if (shown < 0) Alignment.CenterStart else Alignment.CenterEnd).width(w).fillMaxHeight(),
        ) {
            androidx.compose.foundation.Canvas(Modifier.matchParentSize()) {
                // A half-ellipse hugging the screen's edge, like a video app's.
                val r = size.height * 0.9f
                val cx = if (shown < 0) -r * 0.55f else size.width + r * 0.55f
                drawCircle(Color.White.copy(alpha = 0.10f), radius = r, center = androidx.compose.ui.geometry.Offset(cx, size.height / 2))
                val p = pulse.value
                if (p < 1f) drawCircle(Color.White.copy(alpha = 0.12f * (1f - p)), radius = r * (0.6f + 0.4f * p), center = androidx.compose.ui.geometry.Offset(cx, size.height / 2))
            }
            Column(Modifier.align(Alignment.Center), horizontalAlignment = Alignment.CenterHorizontally) {
                Row {
                    // Three chevrons lighting up in turn, pointing the way it's skipping.
                    for (i in 0 until 3) {
                        val k = if (shown < 0) 2 - i else i
                        val lit = ((pulse.value * 3).toInt() == k) || pulse.value >= 1f
                        Icon(
                            if (shown < 0) Ic.left else Ic.right, null,
                            tint = Color.White.copy(alpha = if (lit) 1f else 0.4f),
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
                Text("$label seconds", color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 4.dp))
            }
        }
    }
}

@Composable
private fun SmallIcon(icon: ImageVector, desc: String, small: Boolean = false, onClick: () -> Unit) {
    Box(Modifier.size(if (small) 32.dp else 40.dp).clip(CircleShape).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        Icon(icon, desc, tint = Color.White, modifier = Modifier.size(if (small) 16.dp else 18.dp))
    }
}

/** The day's events, newest first, as a vertical list (fills whatever dead space it's given). */
@Composable
private fun EventList(ctl: PlayerController, st: StreamPlayer.State, modifier: Modifier) {
    val current = ctl.playheadSec(st.positionMs)
    androidx.compose.foundation.lazy.LazyColumn(
        modifier,
        contentPadding = androidx.compose.foundation.layout.PaddingValues(10.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        item(key = "head") {
            Text(plural(ctl.events.size, "event") + " · " + dayLabel(ctl.day), color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(bottom = 2.dp))
        }
        items(ctl.events.asReversed(), key = { it.id }) { e ->
            val on = current != null && current >= e.startSec - 2 && current <= e.endSec
            EventChip(e, on, Modifier.fillMaxWidth()) { ctl.playEvent(e) }
        }
    }
}

/**
 * The day's timeline: the playhead follows the picture (live: the live edge; while switching to a recording, where
 * it's going), and today its right end is live.
 */
@Composable
private fun ThinTimeline(ctl: PlayerController, st: StreamPlayer.State, nowMs: Long, extra: androidx.compose.ui.unit.Dp) {
    val nowSec = if (ctl.isToday()) ctl.nowSec(nowMs) else null
    val live = ctl.tab == "live"
    val head = if (live) nowSec else ctl.headSec(st)
    Timeline(
        ranges = ctl.ranges,
        events = ctl.events,
        nowSec = nowSec,
        playheadSec = head,
        span = ctl.span,
        onSpan = { ctl.span = it },
        onSeek = { ctl.seekNear(it) },
        compact = true,
        extraHeight = extra,
        live = live,
        pendingFrom = nowSec?.let { ctl.pendingFrom(it) },
        onLive = if (nowSec != null && ctl.canLive) { band -> ctl.goLive(band) } else null,
        prev = ctl.prevDay,
        next = ctl.nextDay,
        hasNext = !ctl.isToday(),
        dayKey = ctl.day.toEpochDay(),
        prevLabel = shortDay(ctl.day.minusDays(1)),
        nextLabel = shortDay(ctl.day.plusDays(1)),
        // Only clips (no 24/7): while live there's nothing to scrub through (tap an event to play it); while a clip
        // plays, scrubbing snaps to the clip it comes to rest on (or the next one).
        scrubbable = ctl.timelineView || !live,
        snapToEvents = !ctl.timelineView,
    )
}

/** How much taller the timeline gets where that covers none of the picture (in a panel, or under a fitted picture). */
private val TIMELINE_EXTRA = 30.dp

/** "Today", "Yesterday", "Thu, Dec 4": a day's name at a midnight on the timeline. */
private fun shortDay(d: java.time.LocalDate): String {
    val today = dev.eufyfix.core.api.HomeTime.today()
    return when (d) {
        today -> "Today"
        today.minusDays(1) -> "Yesterday"
        else -> d.format(java.time.format.DateTimeFormatter.ofPattern("EEE, MMM d"))
    }
}

/** The menu: lens, speed, timeline zoom, sound, and the day's totals. */
@Composable
private fun MoreMenu(
    ctl: PlayerController, stState: androidx.compose.runtime.State<StreamPlayer.State>, onAny: () -> Unit, eventsInMenu: Boolean = false, onOpen: (Boolean) -> Unit = {},
    media: MediaActions? = null, pip: (() -> Unit)? = null,
) {
    val st by stState
    var open by remember { mutableStateOf(false) }
    // The less common pan and tilt controls (PtzMore.kt), from the menu.
    var ptzMore by rememberSaveable { mutableStateOf(false) }
    if (ptzMore) PtzMoreSheet(ctl) { ptzMore = false }
    Box {
        Box(Modifier.size(40.dp).clip(CircleShape).background(Color(0x59000000)).border(1.dp, Color(0x33FFFFFF), CircleShape).clickable { open = true; onOpen(true); onAny() }, contentAlignment = Alignment.Center) {
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) { repeat(3) { Box(Modifier.size(4.dp).clip(CircleShape).background(C.text)) } }
        }
        androidx.compose.material3.DropdownMenu(open, onDismissRequest = { open = false; onOpen(false) }, containerColor = C.panel) {
            Column(Modifier.padding(horizontal = 14.dp, vertical = 6.dp).width(270.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                val dual = ctl.dualLens || LensView.stacked(st.width, st.height)
                // Live, the S4 sends the lens chosen (picture-in-picture too); recordings are both lenses, cropped here.
                val pipOk = ctl.tab == "live" && ctl.dualLens
                val inPip = ctl.lens == "pip" || ctl.lens == "pipptz"
                if (dual) MenuRow("Lens", Ic.lens) {
                    val opts = listOf("both" to "Both", "wide" to "Wide", "ptz" to "PTZ") + (if (pipOk) listOf("pip" to "PiP") else emptyList())
                    val sel = if (inPip) (if (pipOk) "pip" else "both") else ctl.lens
                    Segmented(opts, sel, small = true) { if (!(it == "pip" && inPip)) ctl.chooseLens(it); onAny() }
                }
                if (dual && pipOk && inPip) MenuRow("Main picture", IcX.pip) {
                    Segmented(listOf("pip" to "Wide", "pipptz" to "PTZ"), ctl.lens, small = true) { ctl.chooseLens(it); onAny() }
                }
                if (ctl.tab == "playback" && ctl.timelineView && ctl.mode != "clip") MenuRow("Speed", Ic.fastForward) {
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) { for (sp in listOf(1, 2, 4, 8, 16)) Chip("$sp×", ctl.speed == sp, small = true) { ctl.changeSpeed(sp); onAny() } }
                }
                if (!ctl.timelineView) MenuRow("When a clip ends", Ic.repeat) {
                    Segmented(listOf("next" to "Next", "loop" to "Loop", "stop" to "Stop"), ctl.clipEnd, small = true) { ctl.chooseClipEnd(it); onAny() }
                }
                if (ctl.tab == "live" && ctl.dualLens && ctl.device?.hasPtz == true && LensView.wideVisible(ctl.lens, st.width, st.height)) MenuRow("Aim crosshair", Ic.target) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        for (s in CrosshairStyle.entries) CrosshairSwatch(s, ctl.crosshair == s) { ctl.chooseCrosshair(s); onAny() }
                    }
                }
                // Live view resolution, as eufy's app offers it for this camera (short labels to fit the menu).
                androidx.compose.runtime.LaunchedEffect(Unit) { if (ctl.tab == "live") ctl.loadResolution() }
                val res = ctl.resolution
                if (ctl.tab == "live" && res != null && res.options.isNotEmpty()) MenuRow("Resolution", Ic.resolution) {
                    Segmented(res.options.map { it.value.toString() to shortResolution(it.label) }, res.value.toString(), small = true) { ctl.setResolution(it.toInt()); onAny() }
                }
                val nv = ctl.nightVision
                if (ctl.tab == "live" && nv != null) MenuRow("Night vision", Ic.moon) {
                    Segmented(NV_OPTIONS.map { it.first.toString() to it.second }, nv.toString(), small = true) { ctl.setNightVision(it.toInt()); onAny() }
                }
                if (ctl.tab == "live" && ctl.device?.hasPtz == true) Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable { open = false; onOpen(false); ptzMore = true }.padding(vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(IcX.sliders, null, tint = C.text, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(10.dp))
                    Text("Pan and tilt settings", color = C.text, fontSize = 14.sp)
                }
                if (media != null) MediaMenuItems(media, ctl, st, pip) { open = false; onOpen(false) }
                if (media != null) PlayerEventMenuItems(ctl.model, ctl, media.currentEvent(st)) { open = false; onOpen(false) }
                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable { ctl.toggleMute(); onAny() }.padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(if (ctl.muted) Ic.mute else Ic.sound, null, tint = C.text, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(10.dp))
                    Text(if (ctl.muted) "Sound off" else "Sound on", color = C.text, fontSize = 14.sp)
                }
                if (eventsInMenu && ctl.events.isNotEmpty()) MenuRow("Events", Ic.bell) {
                    val current = ctl.playheadSec(st.positionMs)
                    // A plain scrolling column: the menu measures intrinsics, which lazy lists can't answer (crash).
                    Column(Modifier.heightIn(max = 300.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        for (e in ctl.events.asReversed()) {
                            val on = current != null && current >= e.startSec - 2 && current <= e.endSec
                            EventChip(e, on, Modifier.fillMaxWidth()) { ctl.playEvent(e); open = false; onOpen(false) }
                        }
                    }
                }
                if (ctl.tab == "live" && st.phase == StreamPlayer.Phase.PLAYING) Text(
                    "first frame ${"%.1f".format(st.firstFrameMs / 1000.0)} s · buffer ${st.jitterMs} ms · ${"%.0f".format(st.fps)} fps · ${st.width}×${st.height}",
                    color = C.muted, fontSize = 12.sp,
                )
                Text(
                    plural(ctl.events.size, "event") + if (ctl.ranges.isNotEmpty()) " · 24/7 ${"%.1f".format(ctl.ranges.sumOf { it.second - it.first } / 3600.0)} h" else "",
                    color = C.muted, fontSize = 12.sp,
                )
            }
        }
    }
}

@Composable
private fun MenuRow(label: String, icon: ImageVector? = null, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (icon != null) {
                Icon(icon, null, tint = C.muted, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(10.dp))
            }
            Text(label, color = C.muted, fontSize = 12.sp)
        }
        content()
    }
}

@Composable
private fun androidx.compose.foundation.layout.BoxScope.StatusOverlay(stState: androidx.compose.runtime.State<StreamPlayer.State>, ctl: PlayerController, modifier: Modifier) {
    val st by stState
    androidx.compose.animation.AnimatedVisibility(
        ctl.switching != null, Modifier.matchParentSize(),
        enter = androidx.compose.animation.fadeIn(), exit = androidx.compose.animation.fadeOut(),
    ) {
        var kind by remember { mutableStateOf("other") }
        ctl.switching?.let { kind = it } // keep showing it while fading out
        SwitchingOverlay(kind, ctl.switchStage)
    }
    if (ctl.switching != null) return // (instead of "Seeking to…" for the restart)
    if ((ctl.pending == "live" || ctl.pending == "clip") && st.handingOver) {
        // On the way back to live (or from live to a clip): the picture plays on under a light note until the other
        // stream has one.
        Row(
            modifier.clip(RoundedCornerShape(50)).background(Color(0x99000000)).padding(horizontal = 14.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            CircularProgressIndicator(Modifier.size(14.dp), color = Color.White, strokeWidth = 2.dp)
            Spacer(Modifier.width(8.dp))
            Text(if (ctl.pending == "live") "Going live" else "Opening the clip", color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        }
        return
    }
    val seeking = st.seekingTo
    if (seeking != null && st.phase != StreamPlayer.Phase.ERROR) {
        // The old picture stays, dimmed, under a clear "going there" so a seek never looks like a freeze.
        Box(Modifier.matchParentSize().background(Color(0x99000000)))
        Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
            CircularProgressIndicator(Modifier.size(34.dp), color = Color.White, strokeWidth = 3.dp)
            val sec = ((seeking / 1000) - ctl.dayStartSec()).toInt()
            if (ctl.tab == "playback" && sec in 0 until DAY) Text(
                "Seeking to ${clock12(sec, seconds = true)}", color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(top = 10.dp),
            )
        }
        return
    }
    when (st.phase) {
        StreamPlayer.Phase.CONNECTING -> CircularProgressIndicator(modifier.size(34.dp), color = Color.White, strokeWidth = 3.dp)
        StreamPlayer.Phase.ERROR -> Text(st.error ?: "Stream error", color = Color.White, fontSize = 13.sp, modifier = modifier.background(Color(0xAA000000), RoundedCornerShape(8.dp)).padding(10.dp))
        StreamPlayer.Phase.ENDED -> if (ctl.tab == "live") Text("Stream ended", color = Color.White, fontSize = 13.sp, modifier = modifier.background(Color(0xAA000000), RoundedCornerShape(8.dp)).padding(10.dp))
        else -> Unit
    }
}

/** Reconnecting after the phone switched networks: the frozen picture dims under the new network's icon, pulsing. */
@Composable
private fun SwitchingOverlay(kind: String, stage: dev.eufyfix.core.api.ConnectStage?) {
    val t = androidx.compose.animation.core.rememberInfiniteTransition(label = "switch")
    val pulse by t.animateFloat(
        0f, 1f, androidx.compose.animation.core.infiniteRepeatable(androidx.compose.animation.core.tween(1400, easing = androidx.compose.animation.core.LinearEasing)),
        label = "pulse",
    )
    val (icon, label) = when (kind) {
        "wifi" -> Ic.wifi to "Switching to Wi-Fi"
        "cellular" -> Ic.cell to "Switching to mobile data"
        "ethernet" -> Ic.globe to "Switching to Ethernet"
        else -> Ic.globe to "Switching networks"
    }
    androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxSize().background(Color(0xA6000000)), contentAlignment = Alignment.Center) {
        val short = maxHeight < 440.dp
        Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.padding(top = if (short) 40.dp else 0.dp)) {
            if (!short) Box(Modifier.size(96.dp), contentAlignment = Alignment.Center) {
                // Two rings expanding out of the icon, half a cycle apart.
                for (phase in listOf(0f, 0.5f)) {
                    val p = (pulse + phase) % 1f
                    Box(
                        Modifier.size(44.dp).graphicsLayer { scaleX = 1f + p * 1.2f; scaleY = scaleX; alpha = (1f - p) * 0.6f }
                            .border(2.dp, Color(0xFF8FB8FF), CircleShape),
                    )
                }
                Box(Modifier.size(44.dp).background(Color(0x334F8CFF), CircleShape), contentAlignment = Alignment.Center) {
                    Icon(icon, null, tint = Color.White, modifier = Modifier.size(24.dp))
                }
            }
            Text(label + "…", color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 8.dp))
            SwitchSteps(kind, stage, Modifier.padding(top = 14.dp))
        }
    }
}

/**
 * The reconnect as a checklist: done steps ticked, the current one spinning, the rest dim. Never steps back (a
 * relay that starts over is still "connecting").
 */
@Composable
private fun SwitchSteps(kind: String, stage: dev.eufyfix.core.api.ConnectStage?, modifier: Modifier) {
    val now = when (stage?.stage) {
        "punching", "relay" -> 2
        "securing" -> 3
        "connected" -> 4
        else -> 1
    }
    var reached by remember { mutableIntStateOf(1) }
    if (now > reached) reached = now
    var relayed by remember { mutableStateOf(false) }
    if (stage?.stage == "relay" || stage?.path == "relay") relayed = true
    var path by remember { mutableStateOf<String?>(null) }
    stage?.path?.let { path = it }
    val network = when (kind) { "wifi" -> "On Wi-Fi"; "cellular" -> "On mobile data"; "ethernet" -> "On Ethernet"; else -> "On the new network" }
    val steps = listOf(
        network to network,
        (if (kind == "wifi" || kind == "ethernet") "Looking for the HomeBase on your network" else "Asking eufy where the HomeBase is") to "Found the HomeBase",
        (if (relayed) "Connecting through a eufy relay" else "Trying a direct connection") to when (path) {
            "LAN" -> "Connected on your home network"
            "direct" -> "Connected directly over the internet"
            "relay" -> "Connected through a eufy relay"
            else -> "Connected"
        },
        "Securing the connection" to "Secured",
        "Starting the video" to "Video ready",
    )
    Column(
        modifier.widthIn(min = 250.dp).clip(RoundedCornerShape(14.dp)).background(Color(0x66000000))
            .border(1.dp, Color(0x26FFFFFF), RoundedCornerShape(14.dp)).padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        steps.forEachIndexed { i, (active, done) ->
            val state = when { i < reached -> 2; i == reached -> 1; else -> 0 } // done / current / to come
            val tint by androidx.compose.animation.animateColorAsState(
                when (state) { 2 -> Color(0xFF39FF88); 1 -> Color.White; else -> Color(0x66FFFFFF) }, label = "step",
            )
            Row(Modifier.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(18.dp), contentAlignment = Alignment.Center) {
                    when (state) {
                        2 -> Icon(Ic.check, null, tint = tint, modifier = Modifier.size(16.dp))
                        1 -> CircularProgressIndicator(Modifier.size(14.dp), color = Color.White, strokeWidth = 2.dp)
                        else -> Box(Modifier.size(7.dp).border(1.5.dp, tint, CircleShape))
                    }
                }
                Spacer(Modifier.width(10.dp))
                androidx.compose.animation.AnimatedContent(
                    if (state == 2) done else active, label = "stepText",
                    transitionSpec = { androidx.compose.animation.fadeIn() togetherWith androidx.compose.animation.fadeOut() },
                ) { text ->
                    Text(
                        text, color = if (state == 2) Color(0xD9FFFFFF) else tint, fontSize = 13.sp,
                        fontWeight = if (state == 1) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1,
                    )
                }
            }
        }
    }
}

@Composable
private fun LivePanel(ctl: PlayerController, st: StreamPlayer.State) {
    Column(Modifier.padding(horizontal = 14.dp, vertical = 6.dp)) {
        if (st.phase == StreamPlayer.Phase.PLAYING) {
            Text(
                "first frame ${"%.1f".format(st.firstFrameMs / 1000.0)} s · buffer ${st.jitterMs} ms · ${"%.0f".format(st.fps)} fps · ${st.width}×${st.height}",
                color = C.muted, fontSize = 12.sp,
            )
        }
        val nv = ctl.nightVision
        if (nv != null) {
            Row(Modifier.padding(top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Ic.moon, null, tint = C.muted, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(8.dp))
                Segmented(NV_OPTIONS.map { it.first.toString() to it.second }, nv.toString(), small = true) { ctl.setNightVision(it.toInt()) }
            }
        }
        if (ctl.device?.hasPtz == true) PtzPad(ctl)
    }
}

/** The PTZ lens's zoom: + / the level (tap: back to 1×) / -, in a rail as wide as the joystick button. */
@Composable
private fun PtzZoomRail(ctl: PlayerController, modifier: Modifier = Modifier) {
    val z = ctl.ptzZoom
    val haptics = androidx.compose.ui.platform.LocalHapticFeedback.current
    fun set(v: Int) {
        haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.TextHandleMove)
        ctl.zoomPtz(v)
    }
    val shape = RoundedCornerShape(22.dp)
    Column(
        modifier.width(44.dp).clip(shape).background(Color(0x40000000)).border(1.dp, Color(0x33FFFFFF), shape).padding(vertical = 3.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        RailButton(Ic.plus, "Zoom the PTZ lens in", z < 8) { set(z + 1) }
        Text(
            "$z×", color = if (z > 1) Color(0xFF111111) else Color(0xD9FFFFFF), fontSize = 12.sp, fontWeight = FontWeight.Bold, maxLines = 1,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
            modifier = Modifier.width(38.dp).clip(RoundedCornerShape(13.dp)).background(if (z > 1) Color.White else Color.Transparent)
                .clickable(enabled = z > 1, onClickLabel = "Back to 1×") { set(1) }.padding(vertical = 5.dp),
        )
        RailButton(Ic.minus, "Zoom the PTZ lens out", z > 1) { set(z - 1) }
    }
}

@Composable
private fun RailButton(icon: ImageVector, label: String, enabled: Boolean, onClick: () -> Unit) {
    Box(Modifier.size(38.dp).clip(CircleShape).clickable(enabled = enabled, onClick = onClick), contentAlignment = Alignment.Center) {
        Icon(icon, label, tint = Color.White.copy(alpha = if (enabled) 1f else 0.32f), modifier = Modifier.size(18.dp))
    }
}

@Composable
private fun PtzPad(ctl: PlayerController) {
    Row(Modifier.padding(top = 14.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            PadButton(Ic.up, "Tilt up") { ctl.ptz(PtzOp.Move("up")) }
            Row {
                PadButton(Ic.left, "Pan left") { ctl.ptz(PtzOp.Move("left")) }
                PadButton(Ic.home, "Home") { ctl.goToPreset(null) }
                PadButton(Ic.right, "Pan right") { ctl.ptz(PtzOp.Move("right")) }
            }
            PadButton(Ic.down, "Tilt down") { ctl.ptz(PtzOp.Move("down")) }
        }
        Spacer(Modifier.width(20.dp))
        androidx.compose.runtime.LaunchedEffect(Unit) { ctl.loadPresets() }
        Column {
            Text("Presets · hold to save", color = Color(0xE6FFFFFF), fontSize = 12.sp, fontWeight = FontWeight.Medium)
            // 2 × 2 tiles, each the slot's picture (its number small in the corner).
            Column(Modifier.padding(top = 6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                for (row in 0..1) Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    for (col in 0..1) PresetChip(ctl, row * 2 + col)
                }
            }
        }
    }
}

/**
 * A preset slot: tap to go there (preview, never overwriting), hold to save the current position into it: a buzz,
 * then a tick on the slot once the camera has stored it.
 */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun PresetChip(ctl: PlayerController, i: Int) {
    val haptics = androidx.compose.ui.platform.LocalHapticFeedback.current
    var state by remember { mutableStateOf(0) } // 0 idle, 1 saving, 2 saved, 3 failed
    androidx.compose.runtime.LaunchedEffect(state) { if (state >= 2) { kotlinx.coroutines.delay(2_500); state = 0 } }
    val pic = ctl.presetPictures[i]
    // "Empty" only once the camera says nothing is saved there; until then a slot with no picture shows a spinner.
    val empty = ctl.presetSlots?.let { i !in it } ?: false
    val loading = pic == null && !empty && ctl.presetsLoading
    val shape = RoundedCornerShape(9.dp)
    Box(
        Modifier.size(width = 72.dp, height = 48.dp).clip(shape).background(C.panel2)
            .border(1.dp, when (state) { 2 -> C.ok; 3 -> C.bad; else -> Color(0x33FFFFFF) }, shape)
            .combinedClickable(
                onClick = { ctl.goToPreset(i) },
                onLongClick = {
                    haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                    state = 1
                    ctl.savePreset(i) { ok ->
                        state = if (ok) 2 else 3
                        if (ok) haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.Confirm)
                    }
                },
            ),
        contentAlignment = Alignment.Center,
    ) {
        if (pic != null && !empty) androidx.compose.foundation.Image(pic, "Preset ${i + 1}", Modifier.fillMaxSize(), contentScale = androidx.compose.ui.layout.ContentScale.Crop)
        else if (state == 0 && loading) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = C.muted)
        else if (state == 0 && empty) Text("Empty", color = C.muted, fontSize = 11.sp)
        // The slot's number, small, in the corner.
        Box(
            Modifier.align(Alignment.TopStart).padding(3.dp).size(15.dp).clip(CircleShape).background(Color(0x99000000)),
            contentAlignment = Alignment.Center,
        ) { Text("${i + 1}", color = Color.White, fontSize = 9.sp, fontWeight = FontWeight.Bold, lineHeight = 9.sp) }
        when (state) {
            1 -> Box(Modifier.fillMaxSize().background(Color(0x66000000)), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = Color.White) }
            2 -> Box(Modifier.fillMaxSize().background(Color(0x66000000)), contentAlignment = Alignment.Center) { Icon(Ic.check, "Saved preset ${i + 1}", tint = Color.White, modifier = Modifier.size(20.dp)) }
        }
    }
}

@Composable
private fun PadButton(icon: ImageVector, desc: String, onClick: () -> Unit) {
    Box(
        Modifier.padding(2.dp).size(46.dp).clip(RoundedCornerShape(10.dp)).background(C.panel2).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, desc, tint = C.text, modifier = Modifier.size(20.dp)) }
}

private fun playClock(ctl: PlayerController, st: StreamPlayer.State): String {
    val sec = ctl.headSec(st) ?: return "–:––:––"
    return clock12(sec, seconds = true)
}

@Composable
private fun EventChip(e: RecordedEvent, on: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val t = e.types.firstOrNull() ?: "motion"
    Row(
        modifier.clip(RoundedCornerShape(8.dp)).background(if (on) C.warn else C.panel2).clickable(onClick = onClick).padding(horizontal = 9.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (type in e.types.ifEmpty { listOf("motion") }) Icon(Ic.event(type), null, tint = if (on) Color(0xFF111111) else C.eventColor(type).let { if (type == "motion") Color(0xFFA9B1C0) else it }, modifier = Modifier.size(15.dp))
        Spacer(Modifier.width(5.dp))
        Text(clock12(e.startSec), color = if (on) Color(0xFF111111) else C.text, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.width(4.dp))
        Text("${maxOf(1, e.endSec - e.startSec)}s", color = if (on) Color(0xFF333333) else C.muted, fontSize = 11.sp)
        @Suppress("UNUSED_EXPRESSION") t
    }
}

@Composable
fun Segmented(options: List<Pair<String, String>>, selected: String, small: Boolean = false, onSelect: (String) -> Unit) {
    Row(Modifier.clip(RoundedCornerShape(9.dp)).background(C.panel).border(1.dp, C.line, RoundedCornerShape(9.dp)).padding(2.dp).horizontalScroll(rememberScrollState())) {
        for ((value, label) in options) {
            val on = value == selected
            Text(
                label,
                color = if (on) Color.White else C.text,
                fontSize = if (small) 12.sp else 13.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.clip(RoundedCornerShape(7.dp)).background(if (on) C.accent else Color.Transparent).clickable { onSelect(value) }
                    .padding(horizontal = if (small) 10.dp else 12.dp, vertical = if (small) 5.dp else 6.dp),
            )
        }
    }
}

@Composable
fun Chip(label: String, on: Boolean, small: Boolean = false, onClick: () -> Unit) {
    Text(
        label,
        color = if (on) Color.White else C.text,
        fontSize = if (small) 12.sp else 13.sp,
        fontWeight = FontWeight.SemiBold,
        modifier = Modifier.clip(RoundedCornerShape(7.dp)).background(if (on) C.accent else C.panel2).clickable(onClick = onClick)
            .padding(horizontal = if (small) 8.dp else 12.dp, vertical = if (small) 4.dp else 7.dp),
    )
}

@Composable
fun RoundIcon(icon: ImageVector, desc: String, plain: Boolean = false, big: Boolean = false, onClick: () -> Unit) {
    val size = if (big) 56.dp else 40.dp
    Box(
        Modifier.size(size).clip(CircleShape).background(if (plain) Color.Transparent else Color(0x66000000)).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, desc, tint = if (plain) C.text else Color.White, modifier = Modifier.size(if (big) 26.dp else 20.dp)) }
}

/** The day's events heading in the player's events panel / drawer: how many, a way to the Events page, and close. */
@Composable
private fun EventsHeader(ctl: PlayerController, onSeeAll: () -> Unit, onClose: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(start = 14.dp, end = 4.dp, top = 4.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(
            "${dayLabel(ctl.day)} · ${plural(ctl.events.size, "event")}", color = C.text, fontSize = 14.sp, fontWeight = FontWeight.SemiBold,
            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        Text(
            "See all events", color = C.accent, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClick = onSeeAll).padding(horizontal = 8.dp, vertical = 8.dp),
        )
        Box(Modifier.size(40.dp).clip(CircleShape).clickable(onClick = onClose), contentAlignment = Alignment.Center) {
            Icon(Ic.close, "Hide the events", tint = C.muted, modifier = Modifier.size(16.dp))
        }
    }
}

/** "Full HD (1080p)" → "1080p", "4K Ultra" → "4K", "2K HD" → "2K", "Medium" → "Med": eufy's labels, menu-sized. */
private fun shortResolution(label: String): String = when {
    label.startsWith("Full HD") -> "1080p"
    label.startsWith("4K") -> "4K"
    label.startsWith("2K") -> "2K"
    label == "Medium" -> "Med"
    else -> label
}
