package dev.eufyfix.app.ui

import android.app.Activity
import android.content.pm.ActivityInfo
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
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
import dev.eufyfix.core.api.PtzOp
import dev.eufyfix.core.api.RecordedEvent
import kotlinx.coroutines.delay

private val NV_OPTIONS = listOf(1 to "Infrared", 2 to "Spotlight", 0 to "Off") // the eufy app's names and order

@Composable
fun PlayerScreen(model: AppModel, sn: String, startTab: String, event: RecordedEvent?, onClose: () -> Unit) {
    val scope = rememberCoroutineScope()
    val ctl = remember(sn) { PlayerController(model, sn, scope) }
    val st by ctl.player.state.collectAsStateWithLifecycle()
    var fullscreen by remember { mutableStateOf(false) }
    val activity = LocalContext.current as? Activity

    LaunchedEffect(sn) { ctl.open(startTab, event) }
    DisposableEffect(sn) { onDispose { ctl.close() } }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle, ctl) {
        val obs = androidx.lifecycle.LifecycleEventObserver { _, e ->
            if (e == androidx.lifecycle.Lifecycle.Event.ON_STOP) ctl.onBackground()
            else if (e == androidx.lifecycle.Lifecycle.Event.ON_START) ctl.onForeground()
        }
        lifecycle.addObserver(obs)
        onDispose { lifecycle.removeObserver(obs) }
    }
    BackHandler { if (fullscreen) fullscreen = false else onClose() }
    // Fullscreen: landscape, system bars hidden (swipe to peek).
    DisposableEffect(fullscreen) {
        val w = activity?.window
        if (w != null) {
            val c = WindowCompat.getInsetsController(w, w.decorView)
            if (fullscreen) {
                activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                c.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                c.hide(WindowInsetsCompat.Type.systemBars())
            } else {
                activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                c.show(WindowInsetsCompat.Type.systemBars())
            }
        }
        onDispose {
            if (fullscreen) {
                activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                activity?.window?.let { WindowCompat.getInsetsController(it, it.decorView).show(WindowInsetsCompat.Type.systemBars()) }
            }
        }
    }

    // Playback controls float over the picture and fade out; a tap on the video brings them back.
    var controls by remember { mutableStateOf(true) }
    var touched by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(touched, ctl.paused, controls) { if (controls && !ctl.paused) { delay(3500); controls = false } }
    val toggle = { controls = !controls; touched = System.currentTimeMillis() }
    val poke = { controls = true; touched = System.currentTimeMillis() }

    if (fullscreen) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            VideoSurface(ctl.player, st.width, st.height, ctl.lens, Modifier.fillMaxSize(), onTap = toggle)
            StatusOverlay(st, ctl, Modifier.align(Alignment.Center))
            if (controls) {
                Row(Modifier.align(Alignment.TopStart).fillMaxWidth().background(Color(0x66000000)).padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    RoundIcon(Ic.collapse, "Exit fullscreen") { fullscreen = false }
                    Spacer(Modifier.width(8.dp))
                    Text(ctl.device?.name ?: sn, color = Color.White, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                    MoreMenu(ctl, st, onAny = poke)
                }
                if (ctl.tab == "playback") {
                    PlaybackOverlay(ctl, st, poke, withClock = true)
                    Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().background(Color(0x99000000)).padding(horizontal = 10.dp)) {
                        ThinTimeline(ctl, st, onTouch = poke)
                    }
                }
            }
        }
        return
    }

    if (ctl.tab == "playback") {
        PlaybackScreen(ctl, st, sn, onClose, controls, toggle, poke) { fullscreen = true }
        return
    }

    androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxSize().background(C.bg).windowInsetsPadding(WindowInsets.safeDrawing)) {
        val landscape = maxWidth > maxHeight * 1.15f
        val wide = maxWidth >= 560.dp
        val paneW = (maxWidth * 0.36f).coerceIn(300.dp, 400.dp)
        Column(Modifier.fillMaxSize()) {
            // header: back, name, Live/Playback, fullscreen, and a menu for everything occasional
            Row(Modifier.fillMaxWidth().height(52.dp).padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                RoundIcon(Ic.back, "Back", plain = true, onClick = onClose)
                Text(ctl.device?.name ?: sn, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, color = C.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).padding(start = 4.dp))
                Segmented(listOf("live" to "Live", "playback" to "Playback"), ctl.tab) { if (it == "live") ctl.showLive() else ctl.showPlayback() }
                Spacer(Modifier.width(2.dp))
                RoundIcon(Ic.expand, "Fullscreen", plain = true) { fullscreen = true }
                MoreMenu(ctl, st, onAny = {})
            }
            ctl.message?.let { Text(it, color = C.muted, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp)) }
            if (ctl.tab == "live") {
                if (landscape && wide) {
                    Row(Modifier.fillMaxWidth().weight(1f)) {
                        Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.Center) {
                            VideoSurface(ctl.player, st.width, st.height, ctl.lens, Modifier.fillMaxSize())
                            StatusOverlay(st, ctl, Modifier.align(Alignment.Center))
                        }
                        Column(Modifier.width(paneW).fillMaxHeight().verticalScroll(rememberScrollState())) { LivePanel(ctl, st) }
                    }
                } else {
                    Box(Modifier.fillMaxWidth().weight(1f, fill = false), contentAlignment = Alignment.Center) {
                        VideoSurface(ctl.player, st.width, st.height, ctl.lens, Modifier.fillMaxWidth())
                        StatusOverlay(st, ctl, Modifier.align(Alignment.Center))
                    }
                    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) { LivePanel(ctl, st) }
                }
            }
        }
    }
}

/**
 * Playback, video first. The picture is as large as the screen allows (up to the top edge; the header and
 * transport float over it and fade). Under it only the thin timeline. The day's events go wherever there's
 * real dead space: a column beside the picture (wide/landscape), a list under the timeline (a picture limited
 * by width, e.g. phone portrait), else the menu.
 */
@Composable
private fun PlaybackScreen(
    ctl: PlayerController, st: StreamPlayer.State, sn: String, onClose: () -> Unit,
    controls: Boolean, toggle: () -> Unit, poke: () -> Unit, onFullscreen: () -> Unit,
) {
    androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black)) {
        val density = androidx.compose.ui.platform.LocalDensity.current
        val bottomInset = with(density) { WindowInsets.navigationBars.getBottom(this).toDp() }
        val stripH = 56.dp
        val availH = maxHeight - stripH - bottomInset
        // The picture's shape: one lens, both stacked, or both side by side if that's clearly larger here.
        val dual = st.width > 0 && st.height > st.width * 0.9f
        val stacked = if (st.width > 0 && st.height > 0) st.width / (if (dual && ctl.lens != "both") st.height / 2f else st.height.toFloat()) else 16f / 9f
        fun area(a: Float): Float { val w = minOf(maxWidth.value, availH.value * a); return w * w / a }
        val aspect = if (dual && ctl.lens == "both" && area(2f * st.width / (st.height / 2f)) > area(stacked) * 1.2f) 2f * st.width / (st.height / 2f) else stacked
        val picW = minOf(maxWidth, availH * aspect)
        val picH = picW / aspect
        val side = maxWidth - picW
        val below = availH - picH
        val hasEvents = ctl.events.isNotEmpty()
        val eventsSide = hasEvents && side >= 170.dp
        val eventsBelow = hasEvents && !eventsSide && below >= 96.dp

        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().height(if (eventsBelow) picH else availH)) {
                Box(Modifier.weight(1f).fillMaxHeight()) {
                    VideoSurface(ctl.player, st.width, st.height, ctl.lens, Modifier.fillMaxSize(), onTap = toggle)
                    StatusOverlay(st, ctl, Modifier.align(Alignment.Center))
                    // The clock stays; everything else fades with the controls.
                    Text(
                        playClock(ctl, st), color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 13.sp,
                        modifier = Modifier.align(Alignment.BottomStart).padding(10.dp)
                            .background(Color(0x80000000), RoundedCornerShape(8.dp)).padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                    if (controls) {
                        Row(
                            Modifier.align(Alignment.TopStart).fillMaxWidth()
                                .background(androidx.compose.ui.graphics.Brush.verticalGradient(listOf(Color(0xB0000000), Color.Transparent)))
                                .windowInsetsPadding(WindowInsets.statusBars).height(52.dp).padding(horizontal = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            RoundIcon(Ic.back, "Back", plain = true, onClick = onClose)
                            Text(ctl.device?.name ?: sn, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, color = Color.White, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).padding(start = 4.dp))
                            Segmented(listOf("live" to "Live", "playback" to "Playback"), ctl.tab) { if (it == "live") ctl.showLive() else ctl.showPlayback() }
                            Spacer(Modifier.width(2.dp))
                            RoundIcon(Ic.expand, "Fullscreen", plain = true, onClick = onFullscreen)
                            MoreMenu(ctl, st, onAny = poke, eventsInMenu = !eventsSide && !eventsBelow)
                        }
                        PlaybackOverlay(ctl, st, poke, withClock = false, dayNav = true)
                    }
                    ctl.message?.let {
                        Text(it, color = Color.White, fontSize = 13.sp, modifier = Modifier.align(Alignment.TopCenter).padding(top = 64.dp)
                            .background(Color(0x99000000), RoundedCornerShape(8.dp)).padding(horizontal = 10.dp, vertical = 6.dp))
                    }
                }
                if (eventsSide) EventList(ctl, st, Modifier.width(side).fillMaxHeight().background(C.bg).windowInsetsPadding(WindowInsets.statusBars))
            }
            Box(Modifier.fillMaxWidth().height(stripH).background(C.bg).padding(horizontal = 10.dp, vertical = 4.dp)) { ThinTimeline(ctl, st, onTouch = poke) }
            if (eventsBelow) EventList(ctl, st, Modifier.fillMaxWidth().weight(1f).background(C.bg))
            Spacer(Modifier.fillMaxWidth().height(bottomInset).background(C.bg))
        }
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

/** Big transport over the picture: -10 s, play/pause, +10 s; event jumps, clock and speed along the bottom. */
@Composable
private fun androidx.compose.foundation.layout.BoxScope.PlaybackOverlay(ctl: PlayerController, st: StreamPlayer.State, poke: () -> Unit, withClock: Boolean, dayNav: Boolean = false) {
    Row(Modifier.align(Alignment.Center), horizontalArrangement = Arrangement.spacedBy(28.dp), verticalAlignment = Alignment.CenterVertically) {
        RoundIcon(Ic.left, "Back 10 s", big = true) { ctl.skip(-10); poke() }
        RoundIcon(if (ctl.paused || ctl.mode == null) Ic.play else Ic.pause, "Play or pause", big = true) { ctl.togglePlay(); poke() }
        RoundIcon(Ic.right, "Forward 10 s", big = true) { ctl.skip(10); poke() }
    }
    Row(
        Modifier.align(Alignment.BottomCenter).fillMaxWidth().padding(start = 10.dp, end = 10.dp, bottom = if (withClock) 54.dp else if (dayNav) 44.dp else 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RoundIcon(Ic.left, "Previous event") { ctl.nextEvent(false); poke() }
        Spacer(Modifier.width(6.dp))
        RoundIcon(Ic.right, "Next event") { ctl.nextEvent(true); poke() }
        if (withClock) Text(
            playClock(ctl, st), color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 15.sp,
            modifier = Modifier.padding(start = 8.dp).background(Color(0x66000000), RoundedCornerShape(8.dp)).padding(horizontal = 8.dp, vertical = 4.dp),
        )
        Spacer(Modifier.weight(1f))
        if (dayNav) {
            Row(Modifier.clip(RoundedCornerShape(20.dp)).background(Color(0x66000000)), verticalAlignment = Alignment.CenterVertically) {
                RoundIcon(Ic.left, "Previous day", plain = true) { ctl.setDay(ctl.day.minusDays(1), auto = "latest"); poke() }
                Text(dayLabel(ctl.day), color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                if (!ctl.isToday()) RoundIcon(Ic.right, "Next day", plain = true) { ctl.setDay(ctl.day.plusDays(1), auto = "latest"); poke() }
                else Spacer(Modifier.width(14.dp))
            }
            Spacer(Modifier.weight(1f))
        }
        if (ctl.mode != "clip") {
            val speeds = listOf(1, 2, 4, 8, 16)
            Text(
                "${ctl.speed}×", color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 14.sp,
                modifier = Modifier.clip(RoundedCornerShape(16.dp)).background(Color(0x66000000))
                    .clickable { ctl.changeSpeed(speeds[(speeds.indexOf(ctl.speed) + 1) % speeds.size]); poke() }
                    .padding(horizontal = 14.dp, vertical = 8.dp),
            )
        }
    }
}

/** Under the picture (portrait and unfolded): day and clock, the thin timeline, the day's events. */
@Composable
private fun PlaybackStrip(ctl: PlayerController, st: StreamPlayer.State, onTouch: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 10.dp)) {
        Row(Modifier.fillMaxWidth().height(40.dp), verticalAlignment = Alignment.CenterVertically) {
            RoundIcon(Ic.left, "Previous day", plain = true) { ctl.setDay(ctl.day.minusDays(1), auto = "latest") }
            Text(dayLabel(ctl.day), color = C.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            if (!ctl.isToday()) RoundIcon(Ic.right, "Next day", plain = true) { ctl.setDay(ctl.day.plusDays(1), auto = "latest") }
            if (ctl.loading) CircularProgressIndicator(Modifier.padding(start = 8.dp).size(14.dp), strokeWidth = 2.dp, color = C.muted)
            Spacer(Modifier.weight(1f))
            Text(playClock(ctl, st), color = C.text, fontWeight = FontWeight.SemiBold, fontSize = 15.sp, maxLines = 1, modifier = Modifier.padding(end = 4.dp))
        }
        ThinTimeline(ctl, st, onTouch)
        if (ctl.events.isNotEmpty()) {
            val current = ctl.playheadSec(st.positionMs)
            LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.padding(top = 6.dp, bottom = 10.dp)) {
                items(ctl.events.asReversed(), key = { it.id }) { e ->
                    val on = current != null && current >= e.startSec - 2 && current <= e.endSec
                    EventChip(e, on) { ctl.playEvent(e) }
                }
            }
        } else Spacer(Modifier.height(10.dp))
    }
}

@Composable
private fun ThinTimeline(ctl: PlayerController, st: StreamPlayer.State, onTouch: () -> Unit) {
    val nowSec = if (ctl.isToday()) ((System.currentTimeMillis() / 1000) - ctl.dayStartSec()).toInt() else null
    Timeline(
        ranges = ctl.ranges,
        events = ctl.events,
        nowSec = nowSec,
        playheadSec = ctl.playheadSec(st.positionMs),
        span = ctl.span,
        onSpan = { ctl.span = it; onTouch() },
        onSeek = { ctl.seekNear(it); onTouch() },
        compact = true,
    )
}

/** The menu: lens, speed, timeline zoom, sound, and the day's totals. */
@Composable
private fun MoreMenu(ctl: PlayerController, st: StreamPlayer.State, onAny: () -> Unit, eventsInMenu: Boolean = false) {
    var open by remember { mutableStateOf(false) }
    Box {
        Box(Modifier.size(40.dp).clip(CircleShape).clickable { open = true; onAny() }, contentAlignment = Alignment.Center) {
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) { repeat(3) { Box(Modifier.size(4.dp).clip(CircleShape).background(C.text)) } }
        }
        androidx.compose.material3.DropdownMenu(open, onDismissRequest = { open = false }, containerColor = C.panel) {
            Column(Modifier.padding(horizontal = 14.dp, vertical = 6.dp).width(270.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                val dual = st.width > 0 && st.height > st.width * 0.9f
                if (dual) MenuRow("Lens") { Segmented(listOf("both" to "Both", "wide" to "Wide", "ptz" to "PTZ"), ctl.lens, small = true) { ctl.chooseLens(it); onAny() } }
                if (ctl.tab == "playback" && ctl.mode != "clip") MenuRow("Speed") {
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) { for (sp in listOf(1, 2, 4, 8, 16)) Chip("$sp×", ctl.speed == sp, small = true) { ctl.changeSpeed(sp); onAny() } }
                }
                if (ctl.tab == "playback") MenuRow("Timeline") {
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        for ((span, label) in listOf(86400f to "24h", 21600f to "6h", 3600f to "1h", 600f to "10m", 60f to "1m")) {
                            Chip(label, kotlin.math.abs(ctl.span - span) < 1f, small = true) { ctl.span = span; onAny() }
                        }
                    }
                }
                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable { ctl.toggleMute(); onAny() }.padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(if (ctl.muted) Ic.mute else Ic.sound, null, tint = C.text, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(10.dp))
                    Text(if (ctl.muted) "Sound off" else "Sound on", color = C.text, fontSize = 14.sp)
                }
                if (eventsInMenu && ctl.events.isNotEmpty()) MenuRow("Events") {
                    val current = ctl.playheadSec(st.positionMs)
                    androidx.compose.foundation.lazy.LazyColumn(Modifier.heightIn(max = 300.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        items(ctl.events.asReversed(), key = { it.id }) { e ->
                            val on = current != null && current >= e.startSec - 2 && current <= e.endSec
                            EventChip(e, on, Modifier.fillMaxWidth()) { ctl.playEvent(e); open = false }
                        }
                    }
                }
                if (ctl.tab == "playback") Text(
                    plural(ctl.events.size, "event") + if (ctl.ranges.isNotEmpty()) " · 24/7 ${"%.1f".format(ctl.ranges.sumOf { it.second - it.first } / 3600.0)} h" else "",
                    color = C.muted, fontSize = 12.sp,
                )
            }
        }
    }
}

@Composable
private fun MenuRow(label: String, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, color = C.muted, fontSize = 12.sp)
        content()
    }
}

@Composable
private fun androidx.compose.foundation.layout.BoxScope.StatusOverlay(st: StreamPlayer.State, ctl: PlayerController, modifier: Modifier) {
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

@Composable
private fun PtzPad(ctl: PlayerController) {
    Row(Modifier.padding(top = 14.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            PadButton(Ic.up, "Tilt up") { ctl.ptz(PtzOp.Move("up")) }
            Row {
                PadButton(Ic.left, "Pan left") { ctl.ptz(PtzOp.Move("left")) }
                PadButton(Ic.home, "Home") { ctl.ptz(PtzOp.Home) }
                PadButton(Ic.right, "Pan right") { ctl.ptz(PtzOp.Move("right")) }
            }
            PadButton(Ic.down, "Tilt down") { ctl.ptz(PtzOp.Move("down")) }
        }
        Spacer(Modifier.width(20.dp))
        Column {
            Text("Presets", color = C.muted, fontSize = 12.sp)
            Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for (i in 0..3) Chip("${i + 1}", false) { ctl.ptz(PtzOp.Preview(i)) }
            }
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
    val sec = ctl.playheadSec(st.positionMs) ?: return "–:––:––"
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
