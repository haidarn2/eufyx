package dev.eufyfix.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.RecordedEvent

private val TABS = listOf("cameras" to "Cameras", "events" to "Events")

/**
 * The two main pages, Cameras and Events, with a tab bar: at the bottom on a phone-width screen, a rail down the
 * side on a wide one (unfolded). Each page keeps its scroll position across tab switches and trips to the player.
 */
@Composable
fun MainTabs(
    model: AppModel, tab: String, onTab: (String) -> Unit,
    onOpen: (sn: String, tab: String, event: RecordedEvent?) -> Unit, onSettings: () -> Unit,
) {
    val holder = rememberSaveableStateHolder()
    BoxWithConstraints(Modifier.fillMaxSize().background(C.bg)) {
        val rail = maxWidth >= 600.dp
        val page: @Composable (Modifier) -> Unit = { m ->
            Box(m) {
                holder.SaveableStateProvider(tab) {
                    if (tab == "events") EventsScreen(model, onPlay = { e -> onOpen(e.sn, "playback", e) })
                    else HomeScreen(model, onOpen = onOpen, onSettings = onSettings)
                }
            }
        }
        if (rail) {
            Row(Modifier.fillMaxSize()) {
                NavigationRail(containerColor = C.panel, modifier = Modifier.fillMaxHeight()) {
                    for ((key, label) in TABS) NavigationRailItem(
                        selected = tab == key, onClick = { onTab(key) },
                        icon = { Icon(icon(key), null, modifier = Modifier.size(22.dp)) },
                        label = { Text(label, fontSize = 12.sp) },
                        colors = NavigationRailItemDefaults.colors(
                            selectedIconColor = C.text, selectedTextColor = C.text, indicatorColor = C.accent.copy(alpha = 0.25f),
                            unselectedIconColor = C.muted, unselectedTextColor = C.muted,
                        ),
                    )
                }
                page(Modifier.weight(1f).fillMaxHeight().consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.Start)))
            }
        } else {
            Column(Modifier.fillMaxSize()) {
                page(Modifier.weight(1f).fillMaxWidth().consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)))
                NavigationBar(containerColor = C.panel, tonalElevation = 0.dp) {
                    for ((key, label) in TABS) NavigationBarItem(
                        selected = tab == key, onClick = { onTab(key) },
                        icon = { Icon(icon(key), null, modifier = Modifier.size(22.dp)) },
                        label = { Text(label, fontSize = 12.sp) },
                        colors = NavigationBarItemDefaults.colors(
                            selectedIconColor = C.text, selectedTextColor = C.text, indicatorColor = C.accent.copy(alpha = 0.25f),
                            unselectedIconColor = C.muted, unselectedTextColor = C.muted,
                        ),
                    )
                }
            }
        }
    }
}

private fun icon(tab: String) = if (tab == "events") Ic.bell else Ic.cams
