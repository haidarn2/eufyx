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
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.snapshotFlow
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
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.EVENTS_MAX_DAYS
import dev.eufyfix.app.EventsState
import dev.eufyfix.core.api.RecordedEvent
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * Every camera's events, newest first, as one feed across days (like the eufy app's Events tab): it starts at the
 * picked day (today by default) and older days load one at a time as the list nears its end. The date selector shows
 * the day at the top of the list while scrolling; picking a day jumps to it. Filter by camera and by what was
 * detected, tap an event to play it. Each event shows the snapshot the HomeBase keeps with it.
 *
 * Also: a star per event (favourite), a Favourites filter, a person filter (picked on the People page), and
 * press-and-hold (or the select button) to pick events for deleting, after a confirm.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun EventsScreen(model: AppModel, onPlay: (RecordedEvent) -> Unit, onPeople: () -> Unit = {}) {
    val st by model.events.collectAsStateWithLifecycle()
    val home by model.home.collectAsStateWithLifecycle()
    // Fresh each time the page is shown (the HomeBase answers from its cache for 30 s), and kept fresh while shown.
    DisposableEffect(Unit) {
        model.eventsWatched = true
        model.loadEvents()
        onDispose { model.eventsWatched = false; dev.eufyfix.app.media.ClipDownloads.saved.clear() }
    }
    var camera by model::eventsCamera
    var type by rememberSaveable { mutableStateOf<String?>(null) }
    var favOnly by rememberSaveable { mutableStateOf(false) }
    val person = model.eventsPerson
    // Selecting events to delete: press and hold one (or the select button) to start.
    val selected = remember { mutableStateMapOf<String, RecordedEvent>() }
    var selecting by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    val context = LocalContext.current
    androidx.activity.compose.BackHandler(enabled = selecting) { selecting = false; selected.clear() }
    var picking by remember { mutableStateOf(false) }
    // After EMPTY_PAUSE days in a row with nothing to show, the feed stops looking further back until asked; days
    // before this index don't count towards that.
    var resumeAt by rememberSaveable { mutableIntStateOf(0) }
    val extra: ((RecordedEvent) -> Boolean)? = remember(favOnly, person) {
        if (!favOnly && person == null) null else { e -> (!favOnly || e.favorite) && (person == null || personIn(person, e)) }
    }
    val feed = remember(st, camera, type, resumeAt, extra) { buildFeed(st, camera, type, resumeAt, extra) }
    val rows = feed.rows
    val order = model.settings.cameraOrder
    val cams = remember(home.cameras, order) {
        home.cameras.sortedWith(compareBy({ order.indexOf(it.sn).let { i -> if (i < 0) Int.MAX_VALUE else i } }, { it.name.lowercase() }))
    }
    val names = remember(home.cameras) { home.cameras.associate { it.sn to it.name } }
    val gridState = rememberLazyGridState()
    val scope = rememberCoroutineScope()
    // The day at the top of the list, for the date selector: follows the scrolling (and loads nothing).
    val topDay by remember(feed) { derivedStateOf { rows.getOrNull(gridState.firstVisibleItemIndex)?.day ?: feed.start } }
    // A day to bring to the top once its header is in the list (after a filter change, or ‹ onto the day loading).
    var pendingDay by remember { mutableStateOf<LocalDate?>(null) }
    LaunchedEffect(feed, pendingDay) {
        val p = pendingDay ?: return@LaunchedEffect
        val i = rows.indexOfFirst { it is DayRow && it.day == p }
        if (i >= 0) {
            pendingDay = null
            gridState.scrollToItem(i)
        }
    }
    // The user scrolling takes over from a jump still waiting for its day.
    LaunchedEffect(gridState) { snapshotFlow { gridState.isScrollInProgress }.collect { if (it) pendingDay = null } }
    // A new feed (another start day) starts at the top; a filter change starts the count of empty days again.
    // (Not when the page comes back from the player: the saved key still matches.)
    var seen by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(st.generation, camera, type, favOnly, person?.id) {
        val k = "${st.generation}|$camera|$type|$favOnly|${person?.id}"
        val prev = seen
        seen = k
        if (prev.isEmpty() || prev == k) return@LaunchedEffect
        resumeAt = 0
        if (prev.substringBefore('|') != st.generation.toString()) {
            pendingDay = null
            gridState.scrollToItem(0)
        }
    }
    // Near the end of the list: the next older day (one at a time; the model ignores the call while one loads).
    LaunchedEffect(feed) {
        if (feed.paused || st.end || rows.isEmpty()) return@LaunchedEffect
        snapshotFlow { gridState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1 }
            .map { it >= rows.size - PREFETCH_ROWS }
            .distinctUntilChanged()
            .collect { if (it) model.loadOlderEvents() }
    }

    // Show a day: scroll to it when it's in the feed, else start the feed over from it (or load it next if it's the
    // day just below the feed's end).
    fun goTo(d: LocalDate) {
        val i = rows.indexOfFirst { it is DayRow && it.day == d }
        val last = st.days.lastOrNull()
        when {
            i >= 0 -> scope.launch { gridState.scrollToItem(i) }
            last != null && d == last.day.minusDays(1) && !st.end && last.events != null && st.days.none { it.loading } -> {
                resumeAt = st.days.size
                pendingDay = d
                model.loadOlderEvents()
            }
            else -> model.loadEvents(d)
        }
    }
    // Filters apply to the whole feed; the day on top stays on top.
    fun filter(change: () -> Unit) {
        pendingDay = topDay
        change()
    }
    val top = st.days.firstOrNull()
    val dayCount = feed.counts[topDay]

    androidx.compose.foundation.layout.BoxWithConstraints(
        Modifier.fillMaxSize().background(C.bg).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)),
    ) {
    // A phone on its side: title and day share one row so the list keeps most of the height.
    val short = maxHeight < 480.dp
    Column(Modifier.fillMaxSize().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 744.dp)) {
        val dayPicker: @Composable () -> Unit = {
            IconButton(onClick = { goTo(topDay.minusDays(1)) }) { Icon(Ic.left, "Previous day", tint = C.text, modifier = Modifier.size(20.dp)) }
            Row(
                Modifier.clip(RoundedCornerShape(10.dp)).clickable { picking = true }.padding(horizontal = 10.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Ic.calendar, null, tint = C.muted, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(8.dp))
                Text(dayTitle(topDay), color = C.text, fontWeight = FontWeight.SemiBold, fontSize = 15.sp, maxLines = 1)
            }
            val canNext = topDay < dev.eufyfix.core.api.HomeTime.today()
            IconButton(onClick = { if (canNext) goTo(topDay.plusDays(1)) }, enabled = canNext) {
                Icon(Ic.right, "Next day", tint = if (canNext) C.text else C.line, modifier = Modifier.size(20.dp))
            }
        }
        // The refresh button: the top day again, and back up to it.
        val refresh: () -> Unit = {
            model.loadEvents()
            scope.launch { gridState.scrollToItem(0) }
        }
        if (selecting) {
            // Selection: how many, delete, done.
            Row(Modifier.fillMaxWidth().height(56.dp).padding(start = 8.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = { selecting = false; selected.clear() }) { Icon(Ic.back, "Done", tint = C.text, modifier = Modifier.size(22.dp)) }
                Text(if (selected.isEmpty()) "Select events" else "${selected.size} selected", fontWeight = FontWeight.SemiBold, fontSize = 18.sp, color = C.text, modifier = Modifier.weight(1f))
                TextButton(onClick = {
                    dev.eufyfix.app.media.ClipDownloads.request(model, selected.values.toList()) { names[it] ?: "camera" }
                    selecting = false; selected.clear()
                }, enabled = selected.isNotEmpty()) {
                    Icon(IcX.download, null, tint = if (selected.isNotEmpty()) C.text else C.muted, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Download", color = if (selected.isNotEmpty()) C.text else C.muted)
                }
                if (deleting) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = C.text)
                else TextButton(onClick = { if (selected.isNotEmpty()) confirmDelete = true }, enabled = selected.isNotEmpty()) {
                    Icon(IcX.trash, null, tint = if (selected.isNotEmpty()) C.bad else C.muted, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Delete", color = if (selected.isNotEmpty()) C.bad else C.muted)
                }
            }
        } else if (short) {
            Row(Modifier.fillMaxWidth().height(56.dp).padding(start = 20.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Events", fontWeight = FontWeight.SemiBold, fontSize = 20.sp, color = C.text)
                Spacer(Modifier.width(12.dp))
                dayPicker()
                Spacer(Modifier.weight(1f))
                if (dayCount != null) Text(plural(dayCount, "event"), color = C.muted, fontSize = 12.sp, maxLines = 1)
                IconButton(onClick = onPeople) { Icon(IcLock.people, "People", tint = C.text, modifier = Modifier.size(20.dp)) }
                IconButton(onClick = { selecting = true }) { Icon(IcLock.select, "Select", tint = C.text, modifier = Modifier.size(20.dp)) }
                IconButton(onClick = refresh) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
            }
        } else {
            // Title and refresh.
            Row(Modifier.fillMaxWidth().height(56.dp).padding(start = 20.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Events", fontWeight = FontWeight.SemiBold, fontSize = 20.sp, color = C.text, modifier = Modifier.weight(1f))
                IconButton(onClick = onPeople) { Icon(IcLock.people, "People", tint = C.text, modifier = Modifier.size(20.dp)) }
                IconButton(onClick = { selecting = true }) { Icon(IcLock.select, "Select", tint = C.text, modifier = Modifier.size(20.dp)) }
                IconButton(onClick = refresh) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
            }
            // Day: ‹ label ›, the label opens a calendar.
            Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                dayPicker()
                Spacer(Modifier.weight(1f))
                if (dayCount != null) Text(plural(dayCount, "event"), color = C.muted, fontSize = 12.sp, maxLines = 1, modifier = Modifier.padding(end = 12.dp))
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
                        DropdownMenuItem(text = { Text("All cameras", color = C.text) }, onClick = { filter { camera = null }; open = false })
                        for (c in cams) DropdownMenuItem(text = { Text(c.name, color = C.text) }, onClick = { filter { camera = c.sn }; open = false })
                    }
                }
            }
            // Its own key: "person" is the detection-type chip's below, and a LazyRow throws on a repeated key.
            if (person != null) item(key = "who") {
                var open by remember { mutableStateOf(false) }
                Box {
                    FilterChip(if (person.stranger) "Stranger" else person.name ?: "Person", selected = true, vector = Ic.person, dropdown = true) { open = true }
                    DropdownMenu(open, onDismissRequest = { open = false }, containerColor = C.panel) {
                        DropdownMenuItem(text = { Text("Everyone (clear)", color = C.text) }, onClick = { filter { model.eventsPerson = null }; open = false })
                        // The days they were seen on (their face pictures), newest first.
                        for (d in sightingDays(person).take(20)) DropdownMenuItem(text = { Text("Seen ${dayLabel(d)}", color = C.text) }, onClick = { goTo(d); open = false })
                    }
                }
            }
            if (EventActions.FAVOURITES) item(key = "fav") { FilterChip("Favourites", selected = favOnly, vector = IcLock.star, vectorTint = EventActions.star) { filter { favOnly = !favOnly } } }
            item(key = "all") { FilterChip("All", selected = type == null) { filter { type = null } } }
            for (t in listOf("person", "vehicle", "pet", "motion")) item(key = t) {
                FilterChip(EVENT_LABEL[t] ?: t, selected = type == t, icon = t) { filter { type = if (type == t) null else t } }
            }
        }

        PullToRefreshBox(
            isRefreshing = top != null && top.loading && top.events != null,
            onRefresh = { model.loadEvents() },
            modifier = Modifier.fillMaxSize(),
        ) {
            if (rows.isEmpty()) Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp, color = C.muted)
            } else LazyVerticalGrid(
                state = gridState,
                // One column on every screen (same list folded or unfolded); rows stop growing past 720 dp.
                columns = GridCells.Fixed(1),
                contentPadding = PaddingValues(start = 12.dp, end = 12.dp, top = 4.dp, bottom = 16.dp + LocalBottomClearance.current),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.fillMaxSize(),
            ) {
                items(
                    rows,
                    key = { it.key },
                    span = { if (it is EventItem) GridItemSpan(1) else GridItemSpan(maxLineSpan) },
                    contentType = { it.type },
                ) { r ->
                    when (r) {
                        is DayRow -> DayHeader(r.day, r.count, r.first)
                        // Grouped by hour: "5 PM".
                        is HourRow -> Text(hourLabel(r.hour), color = C.muted, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 8.dp, top = 12.dp, bottom = 4.dp))
                        is EventItem -> {
                            val k = r.e.sn + "/" + r.e.id
                            EventRow(
                                model, r.e, names[r.e.sn] ?: r.e.sn,
                                checked = if (selecting) k in selected else null,
                                onLongClick = { selecting = true; selected[k] = r.e },
                                onDownload = if (selecting) null else ({ dev.eufyfix.app.media.ClipDownloads.request(model, listOf(r.e)) { names[it] ?: "camera" } }),
                                onStar = if (selecting || !EventActions.FAVOURITES) null else ({
                                    scope.launch {
                                        EventActions.toggleFavorite(model, r.e)?.let { err -> android.widget.Toast.makeText(context, "Couldn't change it: $err", android.widget.Toast.LENGTH_SHORT).show() }
                                    }
                                }),
                            ) {
                                if (selecting) { if (k in selected) selected.remove(k) else selected[k] = r.e } else onPlay(r.e)
                            }
                        }
                        is LoadingRow -> Box(Modifier.fillMaxWidth().padding(vertical = 18.dp), contentAlignment = Alignment.Center) {
                            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = C.muted)
                        }
                        is ErrorRow -> FeedNote("Couldn't load ${dayLabel(r.day).let { if (it == "Today" || it == "Yesterday") it.lowercase() else it }}: ${r.message}", "Retry") {
                            model.retryEventsDay(r.day)
                        }
                        is PauseRow -> FeedNote(r.message, "Look further back") { resumeAt = st.days.size }
                        is EndRow -> FeedNote("Showing $EVENTS_MAX_DAYS days, back to ${shortDate(r.day)}.", "Continue from ${shortDate(r.next)}") {
                            model.loadEvents(r.next)
                        }
                    }
                }
            }
            if (top != null && top.error != null && top.events != null) {
                Text(
                    "Couldn't refresh: ${top.error}", color = C.text, fontSize = 12.sp,
                    modifier = Modifier.align(Alignment.BottomCenter).padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 16.dp + LocalBottomClearance.current)
                        .background(C.panel2, RoundedCornerShape(10.dp)).padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }
    }
    }

    if (confirmDelete) DeleteEventsDialog(
        selected.size,
        onConfirm = {
            confirmDelete = false
            deleting = true
            val list = selected.values.toList()
            scope.launch {
                val (gone, msg) = EventActions.delete(model, list)
                for (g in gone) selected.remove(g)
                deleting = false
                if (selected.isEmpty()) selecting = false
                android.widget.Toast.makeText(context, msg, android.widget.Toast.LENGTH_LONG).show()
            }
        },
        onDismiss = { confirmDelete = false },
    )

    if (picking) {
        val zone = ZoneOffset.UTC
        val tall = androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp >= 560
        val state = rememberDatePickerState(
            initialSelectedDateMillis = topDay.atStartOfDay(zone).toInstant().toEpochMilli(),
            initialDisplayMode = if (tall) androidx.compose.material3.DisplayMode.Picker else androidx.compose.material3.DisplayMode.Input,
            selectableDates = object : SelectableDates {
                override fun isSelectableDate(utcTimeMillis: Long) = Instant.ofEpochMilli(utcTimeMillis).atZone(zone).toLocalDate() <= dev.eufyfix.core.api.HomeTime.today()
                override fun isSelectableYear(year: Int) = year <= dev.eufyfix.core.api.HomeTime.today().year
            },
        )
        DatePickerDialog(
            onDismissRequest = { picking = false },
            confirmButton = {
                TextButton(onClick = {
                    state.selectedDateMillis?.let { goTo(Instant.ofEpochMilli(it).atZone(zone).toLocalDate()) }
                    picking = false
                }) { Text("Show") }
            },
            dismissButton = { TextButton(onClick = { picking = false }) { Text("Cancel") } },
            colors = DatePickerDefaults.colors(containerColor = C.panel),
        ) { DatePicker(state, colors = DatePickerDefaults.colors(containerColor = C.panel)) }
    }
}

/** Rows this close to the end of the list start loading the next older day (about a screen ahead). */
private const val PREFETCH_ROWS = 12

/** Days in a row with nothing to show before the feed stops looking further back on its own. */
private const val EMPTY_PAUSE = 7

/** One row of the events list, with the day it belongs to (the date selector follows the top row's day). */
private sealed class FeedRow(val key: String, val day: LocalDate, val type: Int)
private class DayRow(day: LocalDate, val count: Int?, val first: Boolean) : FeedRow("d$day", day, 0)
private class HourRow(day: LocalDate, val hour: Int, n: Int) : FeedRow("d$day-h$hour#$n", day, 1)
private class EventItem(day: LocalDate, val e: RecordedEvent) : FeedRow("e${e.sn}${e.id}", day, 2)
private class LoadingRow(day: LocalDate) : FeedRow("l$day", day, 3)
private class ErrorRow(day: LocalDate, val message: String) : FeedRow("x$day", day, 4)
private class PauseRow(day: LocalDate, val message: String) : FeedRow("pause", day, 4)
private class EndRow(day: LocalDate, val next: LocalDate) : FeedRow("end", day, 4)

private class Feed(val start: LocalDate, val rows: List<FeedRow>, val counts: Map<LocalDate, Int>, val paused: Boolean)

/** The feed's days as list rows, filtered: per day a header, then its events under hour headers. */
private fun buildFeed(st: EventsState, camera: String?, type: String?, resumeAt: Int, extra: ((RecordedEvent) -> Boolean)? = null): Feed {
    val rows = ArrayList<FeedRow>()
    val counts = HashMap<LocalDate, Int>()
    val filtered = camera != null || type != null || extra != null
    var emptyRun = 0
    var emptyNewest: LocalDate? = null
    for ((i, d) in st.days.withIndex()) {
        val shown = d.events?.let { all ->
            if (!filtered) all else all.filter { e ->
                (camera == null || e.sn == camera) && (type == null || type in e.types.ifEmpty { listOf("motion") }) && (extra == null || extra(e))
            }
        }
        rows += DayRow(d.day, shown?.size, i == 0)
        when {
            shown == null && d.error != null -> rows += ErrorRow(d.day, d.error)
            shown == null -> rows += LoadingRow(d.day)
            else -> {
                counts[d.day] = shown.size
                var lastHour = -1
                var headers = 0
                for (e in shown) {
                    val h = e.startSec / 3600
                    if (h != lastHour) {
                        lastHour = h
                        headers++
                        // Unique even if an hour comes round again (keys must never repeat in a lazy list).
                        rows += HourRow(d.day, h, headers)
                    }
                    rows += EventItem(d.day, e)
                }
                if (shown.isNotEmpty()) emptyRun = 0
                else if (i >= resumeAt) {
                    if (emptyRun == 0) emptyNewest = d.day
                    emptyRun++
                }
            }
        }
    }
    val last = st.days.lastOrNull()
    val paused = emptyRun >= EMPTY_PAUSE && !st.end && last != null && !last.loading && last.events != null
    if (paused && last != null) {
        val what = if (filtered) "No matching events" else "No events"
        rows += PauseRow(last.day, "$what from ${shortDate(last.day)} to ${shortDate(emptyNewest ?: last.day)}.")
    }
    if (st.end && last != null) rows += EndRow(last.day, last.day.minusDays(1))
    return Feed(st.start, rows, counts, paused)
}

/** A day's header in the feed: "Today", "Yesterday", "Thu, Dec 3", with its count (once loaded) on the right. */
@Composable
private fun DayHeader(day: LocalDate, count: Int?, first: Boolean) {
    Row(
        Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, top = if (first) 4.dp else 20.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(dayLabel(day), color = C.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, modifier = Modifier.weight(1f))
        if (count != null) Text(if (count == 0) "No events" else plural(count, "event"), color = C.muted, fontSize = 12.sp, maxLines = 1)
    }
}

/** A line of text in the feed with an action under it (a day's error, the end of the feed). */
@Composable
private fun FeedNote(text: String, action: String, onAction: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(text, color = C.muted, fontSize = 13.sp, textAlign = TextAlign.Center)
        TextButton(onClick = onAction) { Text(action) }
    }
}

private fun shortDate(d: LocalDate): String =
    d.format(java.time.format.DateTimeFormatter.ofPattern(if (d.year == dev.eufyfix.core.api.HomeTime.today().year) "MMM d" else "MMM d, yyyy", java.util.Locale.getDefault()))

@Composable
private fun FilterChip(
    label: String, selected: Boolean, icon: String? = null, dropdown: Boolean = false,
    vector: ImageVector? = null, vectorTint: Color = C.text, onClick: () -> Unit,
) {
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
        if (vector != null) {
            Icon(vector, null, tint = vectorTint, modifier = Modifier.size(15.dp))
            Spacer(Modifier.width(6.dp))
        }
        Text(label, color = if (selected) C.text else Color(0xFFC3C8D2), fontSize = 13.sp, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1)
        if (dropdown) {
            Spacer(Modifier.width(4.dp))
            Icon(Ic.down, null, tint = C.muted, modifier = Modifier.size(14.dp))
        }
    }
}

/**
 * One event: picture, what was detected, camera, time. `checked` non-null: the list is selecting (a tick shows it);
 * `onLongClick` starts selecting; `onStar` makes the favourite star a button (else it shows only when set);
 * `onDownload` adds a download button (a spinner while that clip downloads).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun EventRow(
    model: AppModel, e: RecordedEvent, camera: String?, selected: Boolean = false,
    checked: Boolean? = null, onLongClick: (() -> Unit)? = null, onStar: (() -> Unit)? = null, onDownload: (() -> Unit)? = null, onClick: () -> Unit,
) {
    // The picture: from memory at once if it's there (no flash when scrolling back), else loaded while visible.
    var pic by remember(e.sn, e.id) { mutableStateOf<ImageBitmap?>(model.cachedEventPicture(e)) }
    var tried by remember(e.sn, e.id) { mutableStateOf(pic != null) }
    LaunchedEffect(e.sn, e.id) {
        if (pic == null) {
            kotlinx.coroutines.delay(150) // a row flung straight past never asks the HomeBase at all
            pic = model.eventPicture(e)
            tried = true
        }
    }
    val types = e.types.ifEmpty { listOf("motion") }
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
            .then(if (selected) Modifier.background(C.accent.copy(alpha = 0.16f)).border(1.dp, C.accent.copy(alpha = 0.55f), RoundedCornerShape(12.dp)) else Modifier)
            .then(if (checked == true) Modifier.background(C.bad.copy(alpha = 0.12f)) else Modifier)
            .then(if (onLongClick != null) Modifier.combinedClickable(onLongClick = onLongClick, onClick = onClick) else Modifier.clickable(onClick = onClick))
            .padding(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (checked != null) {
            Box(
                Modifier.padding(end = 8.dp).size(22.dp).clip(RoundedCornerShape(6.dp))
                    .background(if (checked) C.bad else Color.Transparent).border(1.5.dp, if (checked) C.bad else C.muted, RoundedCornerShape(6.dp)),
                contentAlignment = Alignment.Center,
            ) { if (checked) Icon(Ic.check, "Selected", tint = Color.White, modifier = Modifier.size(15.dp)) }
        }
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
        if (onDownload != null) {
            if (dev.eufyfix.app.media.ClipDownloads.isBusy(e)) Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = C.accent)
            } else if (dev.eufyfix.app.media.ClipDownloads.isSaved(e)) IconButton(onClick = onDownload) {
                Icon(Ic.check, "Saved; download it again", tint = C.ok, modifier = Modifier.size(20.dp))
            } else IconButton(onClick = onDownload) { Icon(IcX.download, "Download the clip", tint = C.muted, modifier = Modifier.size(20.dp)) }
        }
        if (onStar != null) IconButton(onClick = onStar) {
            Icon(
                if (e.favorite) IcLock.starFilled else IcLock.star, if (e.favorite) "Remove from favourites" else "Add to favourites",
                tint = if (e.favorite) EventActions.star else C.muted, modifier = Modifier.size(20.dp),
            )
        } else if (e.favorite && EventActions.FAVOURITES) Icon(IcLock.starFilled, "Favourite", tint = EventActions.star, modifier = Modifier.padding(horizontal = 8.dp).size(16.dp))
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
