package dev.eufyfix.app.ui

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
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.media.StreamPlayer
import dev.eufyfix.core.api.RecordedEvent

// Playback for a camera without 24/7: the day's events as clips (in time order), one playing at a time.

/** Clip time, day, previous / play / next and how far into the clip: one block for the strip and the panel. */
@Composable
private fun ClipControls(ctl: PlayerController, st: StreamPlayer.State, modifier: Modifier = Modifier, oneRow: Boolean = false) {
    val events = ctl.events
    val index = ctl.clip?.let { c -> events.indexOfFirst { it.id == c.id } } ?: -1
    val ended = ctl.mode == "clip" && (st.phase == StreamPlayer.Phase.ENDED || st.phase == StreamPlayer.Phase.ERROR)
    val time = ctl.playheadSec(st.positionMs)?.let { clock12(it, seconds = true) } ?: ctl.clip?.let { clock12(it.startSec, seconds = true) } ?: "–:––:––"
    val count = when {
        index >= 0 -> "${index + 1} of ${events.size}"
        ctl.loading -> ""
        else -> plural(events.size, "event")
    }
    val day: @Composable () -> Unit = {
        ClipIcon(Ic.left, "Previous day", small = true) { ctl.setDay(ctl.day.minusDays(1), auto = "latest") }
        Text(dayLabel(ctl.day), color = Color(0xCCFFFFFF), fontSize = 12.sp, maxLines = 1)
        if (!ctl.isToday()) ClipIcon(Ic.right, "Next day", small = true) { ctl.setDay(ctl.day.plusDays(1), auto = "latest") }
        if (ctl.loading) CircularProgressIndicator(Modifier.padding(start = 8.dp).size(12.dp), strokeWidth = 2.dp, color = Color.White)
    }
    val transport: @Composable () -> Unit = {
        ClipIcon(Ic.prevClip, "Previous clip", enabled = ctl.hasClip(false)) { ctl.stepClip(false) }
        Box(Modifier.size(38.dp).clip(CircleShape).background(Color.White).clickable { ctl.clipPlayPause() }, contentAlignment = Alignment.Center) {
            Icon(if (ctl.paused || ctl.mode == null || ended) Ic.play else Ic.pause, "Play or pause", tint = Color(0xFF111111), modifier = Modifier.size(18.dp))
        }
        ClipIcon(Ic.nextClip, "Next clip", enabled = ctl.hasClip(true)) { ctl.stepClip(true) }
    }
    val progress = if (ended && st.phase == StreamPlayer.Phase.ENDED) 1f else ctl.clipProgress(st.positionMs) ?: 0f
    if (oneRow) {
        // A phone on its side: everything on one line, so the strip under it keeps the picture mostly clear.
        Column(modifier) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            transport()
            Spacer(Modifier.width(8.dp))
            Text(time, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1)
            Spacer(Modifier.width(4.dp))
            day()
            Spacer(Modifier.weight(1f))
            Text(count, color = Color(0xB3FFFFFF), fontSize = 12.sp, maxLines = 1, modifier = Modifier.padding(end = 6.dp))
        }
        ClipProgress(progress, Modifier.padding(horizontal = 6.dp).fillMaxWidth())
        }
    } else Column(modifier) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 4.dp)) {
            Text(time, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1)
            Spacer(Modifier.width(8.dp))
            day()
            Spacer(Modifier.weight(1f))
            Text(count, color = Color(0xB3FFFFFF), fontSize = 12.sp, maxLines = 1, modifier = Modifier.padding(end = 6.dp))
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            transport()
            Spacer(Modifier.width(10.dp))
            ClipProgress(progress, Modifier.weight(1f).padding(end = 6.dp))
        }
    }
}

/** How far into the clip: a thin bar (clips download as they play, so it shows progress, it doesn't seek). */
@Composable
private fun ClipProgress(f: Float, modifier: Modifier) {
    Box(modifier.height(4.dp).clip(RoundedCornerShape(2.dp)).background(Color(0x40FFFFFF))) {
        Box(Modifier.fillMaxHeight().fillMaxWidth(f.coerceIn(0f, 1f)).background(Color.White))
    }
}

@Composable
private fun ClipIcon(icon: ImageVector, desc: String, small: Boolean = false, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        Modifier.size(if (small) 32.dp else 40.dp).clip(CircleShape).clickable(enabled = enabled, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, desc, tint = if (enabled) Color.White else Color(0x59FFFFFF), modifier = Modifier.size(if (small) 16.dp else 20.dp)) }
}

/**
 * Over the picture's foot (a phone on its side, a squarish unfolded screen): the controls and the day's clips as a
 * strip of thumbnails, the one playing outlined and kept in view.
 */
@Composable
fun ClipOverlay(ctl: PlayerController, st: StreamPlayer.State, short: Boolean, modifier: Modifier) {
    Column(
        modifier.fillMaxWidth()
            .background(Brush.verticalGradient(listOf(Color.Transparent, Color(0xC0000000), Color(0xE0000000))))
            .windowInsetsPadding(WindowInsets.displayCutout).padding(start = 8.dp, end = 8.dp, top = 18.dp, bottom = 10.dp),
    ) {
        ClipControls(ctl, st, oneRow = short)
        Spacer(Modifier.height(8.dp))
        ClipStrip(ctl, thumbW = if (short) 96.dp else 120.dp)
    }
}

@Composable
private fun ClipStrip(ctl: PlayerController, thumbW: Dp) {
    val events = ctl.events
    val list = rememberLazyListState()
    val current = ctl.clip?.id
    LaunchedEffect(current, events) {
        val i = events.indexOfFirst { it.id == current }
        if (i >= 0) list.animateScrollToItem((i - 1).coerceAtLeast(0))
    }
    if (events.isEmpty()) {
        Box(Modifier.fillMaxWidth().height(thumbW * 9f / 16f), contentAlignment = Alignment.Center) {
            if (!ctl.loading) Text("No events on this day", color = Color(0xB3FFFFFF), fontSize = 12.sp)
        }
        return
    }
    LazyRow(state = list, horizontalArrangement = Arrangement.spacedBy(6.dp), contentPadding = PaddingValues(horizontal = 4.dp)) {
        items(events, key = { it.id }) { e -> ClipThumb(ctl.model, e, e.id == current, thumbW) { ctl.playEvent(e) } }
    }
}

@Composable
private fun ClipThumb(model: AppModel, e: RecordedEvent, selected: Boolean, width: Dp, onClick: () -> Unit) {
    val pic = rememberEventPicture(model, e)
    val types = e.types.ifEmpty { listOf("motion") }
    val shape = RoundedCornerShape(8.dp)
    Box(
        Modifier.width(width).aspectRatio(16f / 9f).clip(shape).background(C.panel2)
            .border(if (selected) 2.dp else 1.dp, if (selected) C.accent else Color(0x33FFFFFF), shape).clickable(onClick = onClick),
    ) {
        pic?.let { Image(it, null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize()) }
        Row(Modifier.align(Alignment.TopStart).padding(4.dp).background(Color(0x99000000), RoundedCornerShape(5.dp)).padding(horizontal = 3.dp, vertical = 2.dp)) {
            for (t in types) Icon(Ic.event(t), null, tint = if (t == "motion") Color(0xFFD5DAE3) else C.eventColor(t), modifier = Modifier.size(11.dp))
        }
        Row(
            Modifier.align(Alignment.BottomStart).fillMaxWidth().background(Brush.verticalGradient(listOf(Color.Transparent, Color(0xB0000000))))
                .padding(horizontal = 5.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (selected) {
                Icon(Ic.play, null, tint = Color.White, modifier = Modifier.size(9.dp))
                Spacer(Modifier.width(3.dp))
            }
            Text(clock12(e.startSec), color = Color.White, fontSize = 10.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, modifier = Modifier.weight(1f))
            Text(duration(e), color = Color(0xCCFFFFFF), fontSize = 10.sp, maxLines = 1)
        }
    }
}

/**
 * Under the picture (portrait) or beside it (a big landscape screen): the controls, then the day's clips as rows
 * like the Events page's, the one playing highlighted and kept in view.
 */
@Composable
fun ClipPanel(ctl: PlayerController, st: StreamPlayer.State, modifier: Modifier) {
    val events = ctl.events
    val list = rememberLazyListState()
    val current = ctl.clip?.id
    LaunchedEffect(current, events) {
        val i = events.indexOfFirst { it.id == current }
        if (i >= 0) list.animateScrollToItem((i - 1).coerceAtLeast(0))
    }
    Column(modifier.background(C.bg)) {
        ClipControls(ctl, st, Modifier.padding(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 6.dp))
        Box(Modifier.fillMaxWidth().height(1.dp).background(C.line))
        if (events.isEmpty()) {
            Box(Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.TopCenter) {
                if (ctl.loading) CircularProgressIndicator(Modifier.padding(top = 24.dp).size(24.dp), strokeWidth = 2.dp, color = C.muted)
                else Text("No events on ${dayLabel(ctl.day).let { if (it == "Today" || it == "Yesterday") it.lowercase() else it }}.", color = C.muted, fontSize = 14.sp, modifier = Modifier.padding(top = 24.dp))
            }
        } else LazyColumn(
            state = list,
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(start = 6.dp, end = 6.dp, top = 6.dp, bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            items(events, key = { it.id }) { e -> EventRow(ctl.model, e, camera = null, selected = e.id == current) { ctl.playEvent(e) } }
        }
    }
}

/** An event's picture: from memory at once if it's there, else loaded while shown. */
@Composable
private fun rememberEventPicture(model: AppModel, e: RecordedEvent): ImageBitmap? {
    var pic by remember(e.sn, e.id) { mutableStateOf(model.cachedEventPicture(e)) }
    LaunchedEffect(e.sn, e.id) { if (pic == null) pic = model.eventPicture(e) }
    return pic
}

private fun duration(e: RecordedEvent): String {
    val d = (e.endSec - e.startSec).coerceAtLeast(1)
    return "${d / 60}:${"%02d".format(d % 60)}"
}
