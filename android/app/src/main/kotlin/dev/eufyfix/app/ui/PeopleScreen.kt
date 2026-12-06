package dev.eufyfix.app.ui

import androidx.activity.compose.BackHandler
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
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.Person
import dev.eufyfix.core.api.RecordedEvent
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Face pictures for this run of the app only (never written anywhere). */
private object FacePictures {
    val cache = object : android.util.LruCache<String, ImageBitmap>(12 * 1024 * 1024) {
        override fun sizeOf(key: String, value: ImageBitmap) = value.width * value.height * 4
    }
}

/** How many of the most recent strangers the page lists. */
private const val STRANGERS_SHOWN = 30

/**
 * The faces the HomeBase knows, read-only: named people first, then the most recent strangers, each with the face
 * picture the HomeBase keeps. Tapping one shows the events they appear in.
 */
@Composable
fun PeopleScreen(model: AppModel, onClose: () -> Unit, onPick: (Person) -> Unit) {
    BackHandler(onBack = onClose)
    val home by model.home.collectAsStateWithLifecycle()
    // Any camera on a HomeBase stands for its roster (one HomeBase here; several would each list theirs).
    val cams = remember(home.cameras) { home.cameras.distinctBy { it.stationSn } }
    var people by remember { mutableStateOf<List<Pair<String, Person>>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var reload by remember { mutableIntStateOf(0) }
    LaunchedEffect(cams.map { it.sn }, reload) {
        if (cams.isEmpty()) return@LaunchedEffect
        error = null
        val all = ArrayList<Pair<String, Person>>()
        for (c in cams) {
            runCatching { model.backend.faces(c.sn, fresh = reload > 0) }
                .onSuccess { list -> all += list.map { c.sn to it } }
                .onFailure { error = it.message ?: it.toString() }
        }
        people = all
    }
    val named = people?.filter { !it.second.stranger }.orEmpty()
    val strangers = people?.filter { it.second.stranger }?.sortedByDescending { it.second.lastSeen ?: "" }?.take(STRANGERS_SHOWN).orEmpty()

    Column(Modifier.fillMaxSize().background(C.bg).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onClose) { Icon(Ic.back, "Back", tint = C.text, modifier = Modifier.size(22.dp)) }
            Text("People", fontWeight = FontWeight.SemiBold, fontSize = 18.sp, color = C.text, modifier = Modifier.weight(1f))
            IconButton(onClick = { people = null; reload++ }) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
        }
        val list = people
        when {
            list == null && error == null -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp, color = C.muted)
            }
            list.isNullOrEmpty() -> Column(Modifier.fillMaxSize().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
                Text(error?.let { "Couldn't read the faces: $it" } ?: "The HomeBase knows no faces.", color = C.muted, fontSize = 14.sp, textAlign = TextAlign.Center)
                TextButton(onClick = { people = null; reload++ }) { Text("Try again") }
            }
            else -> LazyVerticalGrid(
                columns = GridCells.Adaptive(104.dp),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 24.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
                modifier = Modifier.fillMaxSize().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 760.dp)
                    .insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)),
            ) {
                item(span = { GridItemSpan(maxLineSpan) }, key = "namedHead") { Heading("Known people", named.size) }
                if (named.isEmpty()) item(span = { GridItemSpan(maxLineSpan) }, key = "noNamed") {
                    Text("Nobody is named yet (people are named in the eufy app).", color = C.muted, fontSize = 13.sp)
                }
                items(named, key = { "n" + it.first + it.second.id }) { (sn, p) -> Face(model, sn, p) { onPick(p) } }
                item(span = { GridItemSpan(maxLineSpan) }, key = "strangersHead") { Heading("Recent strangers", strangers.size) }
                items(strangers, key = { "s" + it.first + it.second.id }) { (sn, p) -> Face(model, sn, p) { onPick(p) } }
            }
        }
    }
}

@Composable
private fun Heading(text: String, n: Int) {
    Row(Modifier.fillMaxWidth().padding(top = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(text, color = C.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        Text("$n", color = C.muted, fontSize = 12.sp)
    }
}

@Composable
private fun Face(model: AppModel, sn: String, p: Person, onClick: () -> Unit) {
    val key = "$sn/${p.id}"
    var pic by remember(key) { mutableStateOf(FacePictures.cache.get(key)) }
    var tried by remember(key) { mutableStateOf(pic != null) }
    LaunchedEffect(key) {
        if (pic == null && p.faces > 0) {
            val jpeg = runCatching { model.backend.facePicture(sn, p.id) }.getOrNull()?.jpeg
            pic = jpeg?.let { j -> withContext(Dispatchers.Default) { android.graphics.BitmapFactory.decodeByteArray(j, 0, j.size)?.asImageBitmap() } }
            pic?.let { FacePictures.cache.put(key, it) }
        }
        tried = true
    }
    Column(Modifier.clip(RoundedCornerShape(12.dp)).clickable(onClick = onClick).padding(4.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(
            Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(12.dp)).background(C.panel2).border(1.dp, C.line, RoundedCornerShape(12.dp)),
            contentAlignment = Alignment.Center,
        ) {
            val b = pic
            if (b != null) Image(b, null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
            else if (tried) Icon(Ic.person, null, tint = C.muted, modifier = Modifier.size(28.dp))
            else CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = C.muted)
        }
        Spacer(Modifier.height(6.dp))
        Text(if (p.stranger) "Stranger" else p.name ?: "Unnamed", color = C.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(p.lastSeen?.let { seenLabel(it) } ?: "", color = C.muted, fontSize = 11.sp, maxLines = 1)
    }
}

private fun seenLabel(stamp: String): String = runCatching {
    val t = java.time.LocalDateTime.parse(stamp.take(19).replace(' ', 'T'))
    val today = dev.eufyfix.core.api.HomeTime.today()
    when (val d = t.toLocalDate()) {
        today -> "Today"
        today.minusDays(1) -> "Yesterday"
        else -> d.format(java.time.format.DateTimeFormatter.ofPattern(if (d.year == today.year) "MMM d" else "MMM d, yyyy", java.util.Locale.getDefault()))
    }
}.getOrDefault("")

/**
 * Whether [p] appears in [e]: the HomeBase named them in the event's crops, or one of their face pictures was taken
 * while it was recording (give or take a few seconds).
 */
fun personIn(p: Person, e: RecordedEvent): Boolean {
    if (p.id in e.personIds) return true
    if (p.seenAt.isEmpty()) return false
    val s = e.start.take(19)
    val day = s.take(10)
    for (t in p.seenAt) {
        if (!t.startsWith(day)) continue
        val ts = runCatching { java.time.LocalDateTime.parse(t.take(19).replace(' ', 'T')) }.getOrNull() ?: continue
        val start = runCatching { java.time.LocalDateTime.parse(s.replace(' ', 'T')) }.getOrNull() ?: return false
        val end = runCatching { java.time.LocalDateTime.parse(e.end.take(19).replace(' ', 'T')) }.getOrNull() ?: start
        if (!ts.isBefore(start.minusSeconds(SIGHTING_SLACK_S)) && !ts.isAfter(end.plusSeconds(SIGHTING_SLACK_S))) return true
    }
    return false
}

/** The days a person was seen on (newest first). */
fun sightingDays(p: Person): List<java.time.LocalDate> =
    p.seenAt.mapNotNull { runCatching { java.time.LocalDate.parse(it.take(10)) }.getOrNull() }.distinct().sortedDescending()

private const val SIGHTING_SLACK_S = 5L
