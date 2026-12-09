package dev.eufyfix.app.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.media.StreamPlayer

// A camera without 24/7: the day's events as clips (in time order, live after the last), one playing at a time.

/**
 * Under the picture (portrait) or beside it (a big landscape screen), below the player's strip: the day's clips as
 * rows like the Events page's, the one playing highlighted and kept in view (while live: the newest).
 */
@Composable
fun ClipList(ctl: PlayerController, stState: androidx.compose.runtime.State<StreamPlayer.State>, modifier: Modifier, onPicked: () -> Unit = {}) {
    val st by stState
    val events = ctl.events
    val list = rememberLazyListState()
    // The one tapped (at once), else the clip playing, else (24/7) the event the picture is in.
    val head = ctl.headSec(st)
    val under = if (head == null || ctl.tab != "playback") null else events.firstOrNull { head >= it.startSec - 2 && head <= it.endSec }?.id
    val playing = ctl.clip?.id ?: under
    LaunchedEffect(ctl.picked, playing) { if (ctl.picked != null && ctl.picked == playing) ctl.picked = null }
    val current = ctl.picked ?: playing
    LaunchedEffect(current, events) {
        val i = events.indexOfFirst { it.id == current }
        if (i >= 0) list.animateScrollToItem((i - 1).coerceAtLeast(0))
        else if (current == null && events.isNotEmpty()) list.animateScrollToItem(events.lastIndex)
    }
    if (events.isEmpty()) {
        Box(modifier.padding(24.dp), contentAlignment = Alignment.TopCenter) {
            if (ctl.loading) CircularProgressIndicator(Modifier.padding(top = 24.dp).size(24.dp), strokeWidth = 2.dp, color = C.muted)
            else Text("No events on ${dayLabel(ctl.day).let { if (it == "Today" || it == "Yesterday") it.lowercase() else it }}.", color = C.muted, fontSize = 14.sp, modifier = Modifier.padding(top = 24.dp))
        }
        return
    }
    LazyColumn(
        state = list,
        modifier = modifier,
        contentPadding = PaddingValues(start = 6.dp, end = 6.dp, top = 6.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        items(events, key = { it.id }) { e -> EventRow(ctl.model, e, camera = null, selected = e.id == current) { ctl.playEvent(e); onPicked() } }
    }
}
