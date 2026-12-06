package dev.eufyfix.app.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.RecordedEvent

private data class Tab(val key: String, val label: String, val icon: ImageVector)

private val TABS = listOf(
    Tab("cameras", "Cameras", Ic.cams),
    Tab("events", "Events", Ic.bell),
    Tab("settings", "Settings", Ic.settings),
)

/**
 * Extra room a page leaves at the bottom of its scrolling list so the last item clears the floating tab bar (and
 * the gesture area under it). The pages draw edge to edge; the bar floats over them.
 */
val LocalBottomClearance = compositionLocalOf { 0.dp }

/**
 * The main pages, Cameras, Events and Settings: a floating bar at the bottom on a phone-width screen, a slim rail
 * down the side on a wide one (unfolded). Each page keeps its scroll position across tab switches and trips to the
 * player.
 */
@Composable
fun MainTabs(
    model: AppModel, tab: String, onTab: (String) -> Unit,
    onOpen: (sn: String, tab: String, event: RecordedEvent?) -> Unit,
) {
    val holder = rememberSaveableStateHolder()
    androidx.activity.compose.BackHandler(enabled = tab != "cameras") { onTab("cameras") }
    val page: @Composable (Modifier) -> Unit = { m ->
        Box(m) {
            holder.SaveableStateProvider(tab) {
                when (tab) {
                    "events" -> EventsScreen(model, onPlay = { e -> onOpen(e.sn, "playback", e) }, onPeople = { onOpen("", "people", null) })
                    "settings" -> SettingsPage(model)
                    else -> HomeScreen(model, onOpen = onOpen)
                }
            }
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize().background(C.bg)) {
        val nav = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
        if (maxWidth >= 600.dp) {
            Row(Modifier.fillMaxSize()) {
                Rail(tab, onTab)
                // (The rail makes room for the start edge's insets: the page doesn't again.)
                CompositionLocalProvider(LocalBottomClearance provides nav, LocalConsumedInsets provides WindowInsets.safeDrawing.only(WindowInsetsSides.Start)) {
                    page(Modifier.weight(1f).fillMaxHeight())
                }
            }
        } else {
            CompositionLocalProvider(LocalBottomClearance provides nav + BAR_HEIGHT + BAR_GAP * 2) {
                page(Modifier.fillMaxSize())
            }
            // The page fades out under the bar instead of being cut off by it.
            Box(
                Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(nav + BAR_HEIGHT + BAR_GAP * 2 + 12.dp)
                    .background(Brush.verticalGradient(listOf(Color.Transparent, C.bg.copy(alpha = 0.85f), C.bg))),
            )
            FloatingBar(
                tab, onTab,
                Modifier.align(Alignment.BottomCenter)
                    .insetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal))
                    .padding(start = 16.dp, end = 16.dp, bottom = BAR_GAP),
            )
        }
    }
}

private val BAR_HEIGHT = 62.dp
private val BAR_GAP = 10.dp

/** A rounded, slightly see-through capsule: icon over label, the chosen tab lit in the accent under a soft pill. */
@Composable
private fun FloatingBar(tab: String, onTab: (String) -> Unit, modifier: Modifier) {
    val shape = RoundedCornerShape(BAR_HEIGHT / 2)
    BoxWithConstraints(
        modifier.widthIn(max = 420.dp).fillMaxWidth().height(BAR_HEIGHT).clip(shape)
            .background(C.panel.copy(alpha = 0.97f)).border(1.dp, Color(0x1AFFFFFF), shape).padding(5.dp),
    ) {
        val slot = maxWidth / TABS.size
        val index = TABS.indexOfFirst { it.key == tab }.coerceAtLeast(0)
        val x by animateDpAsState(slot * index, spring(dampingRatio = 0.8f, stiffness = 500f), label = "pill")
        // The pill slides between tabs.
        Box(
            Modifier.offset(x = x).width(slot).fillMaxHeight().clip(RoundedCornerShape((BAR_HEIGHT - 10.dp) / 2))
                .background(C.accent.copy(alpha = 0.16f)),
        )
        Row(Modifier.fillMaxSize()) {
            for (t in TABS) {
                val on = t.key == tab
                val tint by animateColorAsState(if (on) C.accent else C.muted, label = "tint")
                Column(
                    Modifier.weight(1f).fillMaxHeight().clip(RoundedCornerShape((BAR_HEIGHT - 10.dp) / 2))
                        .clickable(remember { MutableInteractionSource() }, indication = null) { onTab(t.key) },
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = androidx.compose.foundation.layout.Arrangement.Center,
                ) {
                    Icon(t.icon, t.label, tint = tint, modifier = Modifier.size(22.dp))
                    Spacer(Modifier.height(3.dp))
                    Text(
                        t.label, fontSize = 11.sp, color = if (on) C.text else C.muted, maxLines = 1,
                        fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium,
                    )
                }
            }
        }
    }
}

/** Unfolded: a slim rail down the side, same look as the bar. */
@Composable
private fun Rail(tab: String, onTab: (String) -> Unit) {
    Column(
        // The panel runs under the cutout / bars; the 84 dp of tabs start after them (padding before the width,
        // so the rail grows by the inset instead of squeezing the labels).
        Modifier.fillMaxHeight().background(C.panel)
            .insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Vertical + WindowInsetsSides.Start))
            .width(84.dp)
            .padding(vertical = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        for ((i, t) in TABS.withIndex()) {
            if (t.key == "settings") Spacer(Modifier.weight(1f)) // settings sits at the bottom
            else if (i > 0) Spacer(Modifier.height(8.dp))
            val on = t.key == tab
            val tint by animateColorAsState(if (on) C.accent else C.muted, label = "tint")
            Column(
                Modifier.width(68.dp).clip(RoundedCornerShape(16.dp)).background(if (on) C.accent.copy(alpha = 0.16f) else Color.Transparent)
                    .clickable { onTab(t.key) }.padding(vertical = 10.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Icon(t.icon, t.label, tint = tint, modifier = Modifier.size(22.dp))
                Spacer(Modifier.height(4.dp))
                Text(t.label, fontSize = 11.sp, color = if (on) C.text else C.muted, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1)
            }
        }
    }
}
