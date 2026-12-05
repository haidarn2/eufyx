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

    if (fullscreen) {
        var controls by remember { mutableStateOf(true) }
        var touched by remember { mutableLongStateOf(System.currentTimeMillis()) }
        LaunchedEffect(touched) { delay(3500); controls = false }
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            VideoSurface(ctl.player, st.width, st.height, ctl.lens, Modifier.fillMaxSize(), onTap = { controls = !controls; touched = System.currentTimeMillis() })
            if (controls) {
                Row(Modifier.align(Alignment.TopStart).fillMaxWidth().background(Color(0x66000000)).padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    RoundIcon(Ic.collapse, "Exit fullscreen") { fullscreen = false }
                    Spacer(Modifier.width(8.dp))
                    Text(ctl.device?.name ?: sn, color = Color.White, fontWeight = FontWeight.SemiBold)
                    Spacer(Modifier.weight(1f))
                    if (ctl.tab == "playback") Text(playClock(ctl, st), color = Color.White, fontSize = 13.sp)
                    Spacer(Modifier.width(8.dp))
                    RoundIcon(if (ctl.muted) Ic.mute else Ic.sound, "Sound") { ctl.toggleMute() }
                }
                if (ctl.tab == "playback") Row(Modifier.align(Alignment.Center), horizontalArrangement = Arrangement.spacedBy(28.dp)) {
                    RoundIcon(Ic.left, "Back 10 s", big = true) { ctl.skip(-10); touched = System.currentTimeMillis() }
                    RoundIcon(if (ctl.paused) Ic.play else Ic.pause, "Play or pause", big = true) { ctl.togglePlay(); touched = System.currentTimeMillis() }
                    RoundIcon(Ic.right, "Forward 10 s", big = true) { ctl.skip(10); touched = System.currentTimeMillis() }
                }
            }
            StatusOverlay(st, ctl, Modifier.align(Alignment.Center))
        }
        return
    }

    androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxSize().background(C.bg).windowInsetsPadding(WindowInsets.safeDrawing)) {
        // Wide windows (unfolded, landscape): video beside the controls instead of above them.
        val twoPane = maxWidth >= 700.dp || (maxWidth > maxHeight && maxWidth >= 560.dp)
        val paneW = (maxWidth * 0.38f).coerceIn(320.dp, 420.dp)
        Column(Modifier.fillMaxSize()) {
            // header
            Row(Modifier.fillMaxWidth().height(52.dp).padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                RoundIcon(Ic.back, "Back", plain = true, onClick = onClose)
                Text(ctl.device?.name ?: sn, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, color = C.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).padding(start = 4.dp))
                Segmented(listOf("live" to "Live", "playback" to "Playback"), ctl.tab) { if (it == "live") ctl.showLive() else ctl.showPlayback() }
                Spacer(Modifier.width(4.dp))
                RoundIcon(if (ctl.muted) Ic.mute else Ic.sound, if (ctl.muted) "Unmute" else "Mute", plain = true) { ctl.toggleMute() }
                RoundIcon(Ic.expand, "Fullscreen", plain = true) { fullscreen = true }
            }
            if (twoPane) {
                Row(Modifier.fillMaxWidth().weight(1f)) {
                    Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.Center) {
                        VideoSurface(ctl.player, st.width, st.height, ctl.lens, Modifier.fillMaxSize())
                        StatusOverlay(st, ctl, Modifier.align(Alignment.Center))
                    }
                    Column(Modifier.width(paneW).fillMaxHeight().verticalScroll(rememberScrollState())) { Controls(ctl, st) }
                }
            } else {
                // video
                Box(Modifier.fillMaxWidth().weight(1f, fill = false), contentAlignment = Alignment.Center) {
                    VideoSurface(ctl.player, st.width, st.height, ctl.lens, Modifier.fillMaxWidth())
                    StatusOverlay(st, ctl, Modifier.align(Alignment.Center))
                }
                Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) { Controls(ctl, st) }
            }
        }
    }
}

@Composable
private fun Controls(ctl: PlayerController, st: StreamPlayer.State) {
    val dual = st.width > 0 && st.height > st.width * 0.9f
    if (dual) {
        Row(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("Lens", color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(end = 8.dp))
            Segmented(listOf("both" to "Both", "wide" to "Wide", "ptz" to "PTZ"), ctl.lens, small = true) { ctl.chooseLens(it) }
        }
    }
    ctl.message?.let { Text(it, color = C.muted, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp)) }
    if (ctl.tab == "live") LivePanel(ctl, st) else PlaybackPanel(ctl, st)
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
private fun PlaybackPanel(ctl: PlayerController, st: StreamPlayer.State) {
    val nowSec = if (ctl.isToday()) ((System.currentTimeMillis() / 1000) - ctl.dayStartSec()).toInt() else null
    Column(Modifier.padding(horizontal = 12.dp)) {
        // transport
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(vertical = 6.dp)) {
            Box(Modifier.size(44.dp).clip(CircleShape).background(Color.White).clickable { ctl.togglePlay() }, contentAlignment = Alignment.Center) {
                Icon(if (ctl.paused || ctl.mode == null) Ic.play else Ic.pause, "Play or pause", tint = Color(0xFF111111), modifier = Modifier.size(20.dp))
            }
            Spacer(Modifier.width(6.dp))
            RoundIcon(Ic.left, "Back 10 s", plain = true) { ctl.skip(-10) }
            RoundIcon(Ic.right, "Forward 10 s", plain = true) { ctl.skip(10) }
            Column(Modifier.padding(start = 6.dp).weight(1f)) {
                Text(playClock(ctl, st), color = C.text, fontWeight = FontWeight.SemiBold, fontSize = 17.sp, maxLines = 1, softWrap = false,
                    autoSize = androidx.compose.foundation.text.TextAutoSize.StepBased(minFontSize = 11.sp, maxFontSize = 17.sp))
                Text("${dayLabel(ctl.day)} · ${if (ctl.mode == "clip") "event" else if (ctl.mode == "cont") "24/7" else ""}", color = C.muted, fontSize = 11.5.sp, maxLines = 1)
            }
            RoundIcon(Ic.left, "Previous event", plain = true) { ctl.nextEvent(false) }
            RoundIcon(Ic.right, "Next event", plain = true) { ctl.nextEvent(true) }
        }
        Timeline(
            ranges = ctl.ranges,
            events = ctl.events,
            nowSec = nowSec,
            playheadSec = ctl.playheadSec(st.positionMs),
            span = ctl.span,
            onSpan = { ctl.span = it },
            onSeek = { ctl.seekNear(it) },
        )
        // speed + zoom presets
        @OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
        androidx.compose.foundation.layout.FlowRow(
            Modifier.fillMaxWidth().padding(top = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (ctl.mode != "clip") Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                for (s in listOf(1, 2, 4, 8, 16)) Chip("$s×", ctl.speed == s, small = true) { ctl.changeSpeed(s) }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                for ((span, label) in listOf(86400f to "24h", 21600f to "6h", 3600f to "1h", 600f to "10m", 60f to "1m")) {
                    Chip(label, kotlin.math.abs(ctl.span - span) < 1f, small = true) { ctl.span = span }
                }
            }
        }
        // day nav
        Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            RoundIcon(Ic.left, "Previous day", plain = true) { ctl.setDay(ctl.day.minusDays(1), auto = "latest") }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(Ic.calendar, null, tint = C.muted, modifier = Modifier.size(15.dp))
                Spacer(Modifier.width(6.dp))
                Text(dayLabel(ctl.day), color = C.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            }
            if (!ctl.isToday()) RoundIcon(Ic.right, "Next day", plain = true) { ctl.setDay(ctl.day.plusDays(1), auto = "latest") }
            if (ctl.loading) CircularProgressIndicator(Modifier.padding(start = 8.dp).size(14.dp), strokeWidth = 2.dp, color = C.muted)
            Spacer(Modifier.weight(1f))
            Text(plural(ctl.events.size, "event") + if (ctl.ranges.isNotEmpty()) " · 24/7 ${"%.1f".format(ctl.ranges.sumOf { it.second - it.first } / 3600.0)} h" else "", color = C.muted, fontSize = 12.sp)
        }
        // the day's events
        if (ctl.events.isNotEmpty()) {
            val current = ctl.playheadSec(st.positionMs)
            LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.padding(bottom = 14.dp)) {
                items(ctl.events.asReversed(), key = { it.id }) { e ->
                    val on = current != null && current >= e.startSec - 2 && current <= e.endSec
                    EventChip(e, on) { ctl.playEvent(e) }
                }
            }
        }
    }
}

@Composable
private fun EventChip(e: RecordedEvent, on: Boolean, onClick: () -> Unit) {
    val t = e.types.firstOrNull() ?: "motion"
    Row(
        Modifier.clip(RoundedCornerShape(8.dp)).background(if (on) C.warn else C.panel2).clickable(onClick = onClick).padding(horizontal = 9.dp, vertical = 6.dp),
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
