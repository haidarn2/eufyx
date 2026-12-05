package dev.eufyfix.app.ui

import androidx.compose.foundation.background
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.clip
import androidx.compose.ui.Alignment
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.clickable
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
                // A slim bar (the stock one is 80 dp): icon and label side by side, 52 dp plus the gesture area.
                Row(
                    Modifier.fillMaxWidth().background(C.panel)
                        .windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal))
                        .height(52.dp).padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    for ((key, label) in TABS) {
                        val on = tab == key
                        Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                            Row(
                                Modifier.clip(RoundedCornerShape(18.dp))
                                    .background(if (on) C.accent.copy(alpha = 0.22f) else Color.Transparent)
                                    .clickable { onTab(key) }.padding(horizontal = 16.dp, vertical = 7.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(icon(key), null, tint = if (on) C.text else C.muted, modifier = Modifier.size(20.dp))
                                Spacer(Modifier.width(8.dp))
                                Text(label, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, color = if (on) C.text else C.muted)
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun icon(tab: String) = if (tab == "events") Ic.bell else Ic.cams
