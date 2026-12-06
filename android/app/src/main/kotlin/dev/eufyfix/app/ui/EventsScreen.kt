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
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.DatePickerDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.SelectableDates
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.RecordedEvent
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset

/**
 * Every camera's events for one day, newest first (like the eufy app's Events tab): pick the day, filter by camera
 * and by what was detected, tap one to play it. Each event shows the snapshot the HomeBase keeps with it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun EventsScreen(model: AppModel, onPlay: (RecordedEvent) -> Unit) {
    val st by model.events.collectAsStateWithLifecycle()
    val home by model.home.collectAsStateWithLifecycle()
    // Fresh each time the page is shown (the HomeBase answers from its cache for 30 s), and kept fresh while shown.
    DisposableEffect(Unit) {
        model.eventsWatched = true
        model.loadEvents()
        onDispose { model.eventsWatched = false }
    }
    var camera by model::eventsCamera
    var type by rememberSaveable { mutableStateOf<String?>(null) }
    var picking by remember { mutableStateOf(false) }
    val all = st.events
    val shown = remember(all, camera, type) {
        all?.filter { e -> (camera == null || e.sn == camera) && (type == null || type in e.types.ifEmpty { listOf("motion") }) }
    }
    val order = model.settings.cameraOrder
    val cams = remember(home.cameras, order) {
        home.cameras.sortedWith(compareBy({ order.indexOf(it.sn).let { i -> if (i < 0) Int.MAX_VALUE else i } }, { it.name.lowercase() }))
    }
    val names = remember(home.cameras) { home.cameras.associate { it.sn to it.name } }
    val gridState = rememberLazyGridState()
    // Back to the top when the day or a filter changes (not when the page comes back from the player).
    var listKey by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(st.day, camera, type) {
        val k = "${st.day}|$camera|$type"
        if (listKey.isNotEmpty() && listKey != k) gridState.scrollToItem(0)
        listKey = k
    }

    androidx.compose.foundation.layout.BoxWithConstraints(
        Modifier.fillMaxSize().background(C.bg).windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)),
    ) {
    // A phone on its side: title and day share one row so the list keeps most of the height.
    val short = maxHeight < 480.dp
    Column(Modifier.fillMaxSize().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 744.dp)) {
        val dayPicker: @Composable () -> Unit = {
            IconButton(onClick = { model.loadEvents(st.day.minusDays(1)) }) { Icon(Ic.left, "Previous day", tint = C.text, modifier = Modifier.size(20.dp)) }
            Row(
                Modifier.clip(RoundedCornerShape(10.dp)).clickable { picking = true }.padding(horizontal = 10.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Ic.calendar, null, tint = C.muted, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(8.dp))
                Text(dayTitle(st.day), color = C.text, fontWeight = FontWeight.SemiBold, fontSize = 15.sp, maxLines = 1)
            }
            val canNext = st.day < LocalDate.now()
            IconButton(onClick = { if (canNext) model.loadEvents(st.day.plusDays(1)) }, enabled = canNext) {
                Icon(Ic.right, "Next day", tint = if (canNext) C.text else C.line, modifier = Modifier.size(20.dp))
            }
        }
        if (short) {
            Row(Modifier.fillMaxWidth().height(56.dp).padding(start = 20.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Events", fontWeight = FontWeight.SemiBold, fontSize = 20.sp, color = C.text)
                Spacer(Modifier.width(12.dp))
                dayPicker()
                Spacer(Modifier.weight(1f))
                if (shown != null) Text(plural(shown.size, "event"), color = C.muted, fontSize = 12.sp, maxLines = 1)
                IconButton(onClick = { model.loadEvents() }) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
            }
        } else {
            // Title and refresh.
            Row(Modifier.fillMaxWidth().height(56.dp).padding(start = 20.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Events", fontWeight = FontWeight.SemiBold, fontSize = 20.sp, color = C.text, modifier = Modifier.weight(1f))
                IconButton(onClick = { model.loadEvents() }) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
            }
            // Day: ‹ label ›, the label opens a calendar.
            Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                dayPicker()
                Spacer(Modifier.weight(1f))
                if (shown != null) Text(plural(shown.size, "event"), color = C.muted, fontSize = 12.sp, maxLines = 1, modifier = Modifier.padding(end = 12.dp))
            }
        }
        // Filters: camera (menu), then what was detected.
        LazyRow(
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item(key = "cam") {
                var open by remember { mutableStateOf(false) }
                Box {
                    FilterChip(camera?.let { names[it] ?: it } ?: "All cameras", selected = camera != null, dropdown = true) { open = true }
                    DropdownMenu(open, onDismissRequest = { open = false }, containerColor = C.panel) {
                        DropdownMenuItem(text = { Text("All cameras", color = C.text) }, onClick = { camera = null; open = false })
                        for (c in cams) DropdownMenuItem(text = { Text(c.name, color = C.text) }, onClick = { camera = c.sn; open = false })
                    }
                }
            }
            item(key = "all") { FilterChip("All", selected = type == null) { type = null } }
            for (t in listOf("person", "vehicle", "pet", "motion")) item(key = t) {
                FilterChip(EVENT_LABEL[t] ?: t, selected = type == t, icon = t) { type = if (type == t) null else t }
            }
        }

        PullToRefreshBox(
            isRefreshing = st.loading && all != null,
            onRefresh = { model.loadEvents() },
            modifier = Modifier.fillMaxSize(),
        ) {
            when {
                all == null && st.error == null -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp, color = C.muted)
                }
                all == null -> Message("Couldn't load events: ${st.error}")
                shown.isNullOrEmpty() -> Message(
                    when {
                        all.isEmpty() -> if (st.day == LocalDate.now()) "Nothing recorded yet today." else "Nothing recorded on this day."
                        else -> "No events match these filters."
                    },
                )
                else -> LazyVerticalGrid(
                    state = gridState,
                    // One column on every screen (same list folded or unfolded); rows stop growing past 720 dp.
                    columns = GridCells.Fixed(1),
                    contentPadding = PaddingValues(start = 12.dp, end = 12.dp, top = 4.dp, bottom = 16.dp + LocalBottomClearance.current),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    // Grouped by hour: "5 PM".
                    var lastHour = -1
                    var headers = 0
                    for (e in shown) {
                        val h = e.startSec / 3600
                        if (h != lastHour) {
                            lastHour = h
                            headers++
                            // Unique even if an hour comes round again (keys must never repeat in a lazy list).
                            item(key = "h$h#$headers", span = { GridItemSpan(maxLineSpan) }) {
                                Text(hourLabel(h), color = C.muted, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 8.dp, top = 12.dp, bottom = 4.dp))
                            }
                        }
                        item(key = e.sn + e.id) { EventRow(model, e, names[e.sn] ?: e.sn) { onPlay(e) } }
                    }
                }
            }
            if (st.error != null && all != null) {
                Text(
                    "Couldn't refresh: ${st.error}", color = C.text, fontSize = 12.sp,
                    modifier = Modifier.align(Alignment.BottomCenter).padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 16.dp + LocalBottomClearance.current)
                        .background(C.panel2, RoundedCornerShape(10.dp)).padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }
    }
    }

    if (picking) {
        val zone = ZoneOffset.UTC
        val tall = androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp >= 560
        val state = rememberDatePickerState(
            initialSelectedDateMillis = st.day.atStartOfDay(zone).toInstant().toEpochMilli(),
            initialDisplayMode = if (tall) androidx.compose.material3.DisplayMode.Picker else androidx.compose.material3.DisplayMode.Input,
            selectableDates = object : SelectableDates {
                override fun isSelectableDate(utcTimeMillis: Long) = Instant.ofEpochMilli(utcTimeMillis).atZone(zone).toLocalDate() <= LocalDate.now()
                override fun isSelectableYear(year: Int) = year <= LocalDate.now().year
            },
        )
        DatePickerDialog(
            onDismissRequest = { picking = false },
            confirmButton = {
                TextButton(onClick = {
                    state.selectedDateMillis?.let { model.loadEvents(Instant.ofEpochMilli(it).atZone(zone).toLocalDate()) }
                    picking = false
                }) { Text("Show") }
            },
            dismissButton = { TextButton(onClick = { picking = false }) { Text("Cancel") } },
            colors = DatePickerDefaults.colors(containerColor = C.panel),
        ) { DatePicker(state, colors = DatePickerDefaults.colors(containerColor = C.panel)) }
    }
}

@Composable
private fun Message(text: String) {
    Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.TopCenter) {
        Text(text, color = C.muted, fontSize = 14.sp, modifier = Modifier.padding(top = 40.dp))
    }
}

@Composable
private fun FilterChip(label: String, selected: Boolean, icon: String? = null, dropdown: Boolean = false, onClick: () -> Unit) {
    val shape = RoundedCornerShape(18.dp)
    Row(
        Modifier.height(34.dp).clip(shape)
            .background(if (selected) C.accent.copy(alpha = 0.18f) else C.panel)
            .border(1.dp, if (selected) C.accent.copy(alpha = 0.6f) else C.line, shape)
            .clickable(onClick = onClick).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(Ic.event(icon), null, tint = if (icon == "motion") Color(0xFFA9B1C0) else C.eventColor(icon), modifier = Modifier.size(15.dp))
            Spacer(Modifier.width(6.dp))
        }
        Text(label, color = if (selected) C.text else Color(0xFFC3C8D2), fontSize = 13.sp, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1)
        if (dropdown) {
            Spacer(Modifier.width(4.dp))
            Icon(Ic.down, null, tint = C.muted, modifier = Modifier.size(14.dp))
        }
    }
}

@Composable
internal fun EventRow(model: AppModel, e: RecordedEvent, camera: String?, selected: Boolean = false, onClick: () -> Unit) {
    // The picture: from memory at once if it's there (no flash when scrolling back), else loaded while visible.
    var pic by remember(e.sn, e.id) { mutableStateOf<ImageBitmap?>(model.cachedEventPicture(e)) }
    var tried by remember(e.sn, e.id) { mutableStateOf(pic != null) }
    LaunchedEffect(e.sn, e.id) {
        if (pic == null) {
            pic = model.eventPicture(e)
            tried = true
        }
    }
    val types = e.types.ifEmpty { listOf("motion") }
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
            .then(if (selected) Modifier.background(C.accent.copy(alpha = 0.16f)).border(1.dp, C.accent.copy(alpha = 0.55f), RoundedCornerShape(12.dp)) else Modifier)
            .clickable(onClick = onClick).padding(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.width(136.dp).aspectRatio(16f / 9f).clip(RoundedCornerShape(9.dp)).background(C.panel2),
            contentAlignment = Alignment.Center,
        ) {
            val p = pic
            if (p != null) Image(p, null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
            else if (tried) Icon(Ic.event(types.first()), null, tint = C.muted, modifier = Modifier.size(22.dp))
            val dur = (e.endSec - e.startSec).coerceAtLeast(0)
            if (dur > 0) Text(
                if (dur >= 60) "${dur / 60}:${"%02d".format(dur % 60)}" else "0:${"%02d".format(dur)}",
                color = Color.White, fontSize = 10.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.align(Alignment.BottomEnd).padding(4.dp).background(Color(0x99000000), RoundedCornerShape(5.dp)).padding(horizontal = 5.dp, vertical = 1.dp),
            )
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                for (t in types) {
                    Icon(Ic.event(t), null, tint = if (t == "motion") Color(0xFFA9B1C0) else C.eventColor(t), modifier = Modifier.size(15.dp))
                    Spacer(Modifier.width(4.dp))
                }
                Spacer(Modifier.width(2.dp))
                Text(types.joinToString(" · ") { EVENT_LABEL[it] ?: it }, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, color = C.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Spacer(Modifier.height(3.dp))
            if (camera != null) Text(camera, fontSize = 13.sp, color = Color(0xFFC3C8D2), maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (selected) {
                    Icon(Ic.play, null, tint = C.accent, modifier = Modifier.size(11.dp))
                    Spacer(Modifier.width(4.dp))
                }
                Text(clock12(e.startSec), fontSize = 12.sp, color = if (selected) C.text else C.muted)
            }
        }
    }
}

private fun dayTitle(d: LocalDate): String {
    val label = dayLabel(d)
    return if (label == "Today" || label == "Yesterday") "$label · ${d.format(java.time.format.DateTimeFormatter.ofPattern("MMM d", java.util.Locale.getDefault()))}" else label
}

private fun hourLabel(h: Int): String = when {
    h == 0 -> "12 AM"
    h < 12 -> "$h AM"
    h == 12 -> "12 PM"
    else -> "${h - 12} PM"
}
