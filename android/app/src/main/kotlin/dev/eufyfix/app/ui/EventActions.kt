package dev.eufyfix.app.ui

import android.widget.Toast
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.RecordedEvent
import kotlinx.coroutines.launch

/** Event favourites and deletes, shared by the events list and the player. */
object EventActions {
    /**
     * Favourites are hidden for now: the HomeBase doesn't take eufy's favourite command from here (it answers with
     * zeros and stalls its event list for a minute; CLAUDE.md). Set true again once that works.
     */
    const val FAVOURITES = false

    /** Favourite colour (the star). */
    val star = Color(0xFFF5C451)

    /** Star or unstar; the feed shows the new flag once the HomeBase lists it. Null on success, else the error. */
    suspend fun toggleFavorite(model: AppModel, e: RecordedEvent): String? = try {
        model.backend.setFavorite(e.sn, e.id, !e.favorite)
        model.patchEvents { if (it.sn == e.sn && it.id == e.id) it.copy(favorite = !e.favorite) else it }
        null
    } catch (x: Exception) {
        x.message ?: x.toString()
    }

    /**
     * Delete event recordings (after the user confirmed), per camera, at most 50 per request. Returns the ids the
     * HomeBase no longer lists and a line for the user.
     */
    suspend fun delete(model: AppModel, events: List<RecordedEvent>): Pair<Set<String>, String> {
        val gone = HashSet<String>()
        var left = 0
        var failure: String? = null
        for ((sn, list) in events.groupBy { it.sn }) {
            for (chunk in list.map { it.id }.distinct().chunked(50)) {
                try {
                    val r = model.backend.deleteEvents(sn, chunk)
                    gone += r.deleted.map { "$sn/$it" }
                    left += r.remaining.size
                    if (r.remaining.isNotEmpty() && r.code != null && r.code != 0) failure = "the HomeBase answered code ${r.code}"
                } catch (x: Exception) {
                    left += chunk.size
                    failure = x.message ?: x.toString()
                }
            }
        }
        model.patchEvents { if ("${it.sn}/${it.id}" in gone) null else it }
        val n = gone.size
        val msg = when {
            left == 0 -> if (n == 1) "Event deleted" else "$n events deleted"
            n == 0 -> "Not deleted${failure?.let { ": $it" } ?: ": the HomeBase still lists ${if (left == 1) "it" else "them"}"}"
            else -> "$n deleted, $left not${failure?.let { " ($it)" } ?: ""}"
        }
        return gone to msg
    }
}

/** "Delete N events?" */
@Composable
fun DeleteEventsDialog(count: Int, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (count == 1) "Delete this event?" else "Delete $count events?") },
        text = { Text("The recording${if (count == 1) " is" else "s are"} removed from the HomeBase. This can't be undone.") },
        confirmButton = { TextButton(onClick = onConfirm) { Text("Delete", color = C.bad, fontWeight = FontWeight.SemiBold) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
        containerColor = C.panel,
    )
}

/** The player's event in its menu: favourite and delete (with a confirm). */
object PlayerEventActions {
    /** The event the player asked to delete; [PlayerEventDialog] confirms it (kept outside the menu, which closes). */
    var pendingDelete by mutableStateOf<RecordedEvent?>(null)
}

@Composable
fun PlayerEventMenuItems(model: AppModel, ctl: PlayerController, ev: RecordedEvent?, close: () -> Unit) {
    if (ev == null) return
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    // The player's own list may hold an older copy: the feed's flag wins when it has the event.
    val fav = model.events.value.days.firstNotNullOfOrNull { d -> d.events?.firstOrNull { it.sn == ev.sn && it.id == ev.id } }?.favorite ?: ev.favorite
    if (EventActions.FAVOURITES) EventMenuRow(if (fav) IcLock.starFilled else IcLock.star, if (fav) "Remove from favourites" else "Add to favourites", if (fav) EventActions.star else C.text) {
        close()
        scope.launch {
            val err = EventActions.toggleFavorite(model, ev.copy(favorite = fav))
            if (err == null) ctl.updateEvents { if (it.id == ev.id) it.copy(favorite = !fav) else it }
            Toast.makeText(context, err?.let { "Couldn't change it: $it" } ?: if (fav) "Removed from favourites" else "Added to favourites", Toast.LENGTH_SHORT).show()
        }
    }
    EventMenuRow(IcX.trash, "Delete this event", C.bad) { close(); PlayerEventActions.pendingDelete = ev }
}

/** The player's delete confirm (place once in the player). */
@Composable
fun PlayerEventDialog(model: AppModel, ctl: PlayerController) {
    val ev = PlayerEventActions.pendingDelete ?: return
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    DeleteEventsDialog(
        1,
        onConfirm = {
            PlayerEventActions.pendingDelete = null
            scope.launch {
                val (gone, msg) = EventActions.delete(model, listOf(ev))
                if (gone.isNotEmpty()) ctl.updateEvents { if ("${it.sn}/${it.id}" in gone) null else it }
                Toast.makeText(context, msg, Toast.LENGTH_SHORT).show()
            }
        },
        onDismiss = { PlayerEventActions.pendingDelete = null },
    )
}

@Composable
private fun EventMenuRow(icon: ImageVector, label: String, tint: Color, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable(onClick = onClick).padding(vertical = 7.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, null, tint = tint, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(10.dp))
        Text(label, color = C.text, fontSize = 14.sp)
    }
}
