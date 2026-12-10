package dev.eufyfix.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.backend.Backends

/** The Settings tab: grouped cards, like the rest of the app. */
@Composable
fun SettingsPage(model: AppModel) {
    val s = model.settings
    var sound by remember { mutableStateOf(!s.muted) }
    val context = androidx.compose.ui.platform.LocalContext.current
    val version = remember {
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull() ?: "?"
    }
    Column(
        Modifier.fillMaxSize().background(C.bg)
            .insetsPadding(WindowInsets.safeDrawing.only(androidx.compose.foundation.layout.WindowInsetsSides.Top + androidx.compose.foundation.layout.WindowInsetsSides.Horizontal)),
    ) {
        // Same centred column as the cards below (on a wide screen the title sits over them, not at the far left).
        Row(
            Modifier.fillMaxWidth().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 720.dp).fillMaxWidth()
                .height(56.dp).padding(horizontal = 22.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Settings", fontWeight = FontWeight.SemiBold, fontSize = 20.sp, color = C.text)
        }
        Column(
            Modifier.fillMaxSize().verticalScroll(androidx.compose.foundation.rememberScrollState())
                .wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 720.dp)
                .padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 16.dp + LocalBottomClearance.current),
        ) {
            NotificationSettings(model, Modifier)
            Section("Live and playback", Ic.play) {
                Toggle(Ic.sound, "Start with sound", "Play camera audio as soon as a stream starts.", sound) { sound = it; s.muted = !it }
            }
            Section("Account", Ic.person) {
                Row(
                    Modifier.fillMaxWidth().clickable { model.signOut() }.padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    androidx.compose.material3.Icon(Ic.logout, null, tint = C.bad, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(10.dp))
                    Text("Sign out of eufy", color = C.bad, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                }
            }
            Section("About", Ic.info) {
                Row(Modifier.fillMaxWidth().padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                    androidx.compose.material3.Icon(Ic.info, null, tint = C.muted, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(10.dp))
                    Text("eufyX for Android", color = C.text, fontSize = 15.sp, modifier = Modifier.weight(1f))
                    Text("Version $version", color = C.muted, fontSize = 13.sp)
                }
                Divider()
                UpdateRows()
            }
        }
    }
}


/** Updates (Updates.kt): the automatic check, and what's installed, available or under way. */
@Composable
private fun UpdateRows() {
    val context = androidx.compose.ui.platform.LocalContext.current
    var auto by remember { mutableStateOf(dev.eufyfix.app.Updates.auto(context)) }
    val state by dev.eufyfix.app.Updates.state.collectAsStateWithLifecycle()
    Toggle(Ic.refresh, "Check for updates", "Look for a new eufyX on GitHub when the app starts.", auto) {
        auto = it; dev.eufyfix.app.Updates.setAuto(context, it)
    }
    Divider()
    val debug = dev.eufyfix.app.Updates.debuggable(context)
    val (line, button) = when (val s = state) {
        dev.eufyfix.app.Updates.State.Idle -> "Not checked yet" to "Check now"
        dev.eufyfix.app.Updates.State.Checking -> "Checking…" to null
        dev.eufyfix.app.Updates.State.UpToDate -> "This is the latest version" to "Check again"
        is dev.eufyfix.app.Updates.State.Available -> "Version ${s.release.version} is available" to (if (debug) "Open" else "Update")
        is dev.eufyfix.app.Updates.State.Downloading -> "Downloading… ${(s.progress * 100).toInt()}%" to null
        is dev.eufyfix.app.Updates.State.Installing -> "Installing…" to null
        is dev.eufyfix.app.Updates.State.Failed -> "Couldn't update: ${s.message}" to "Try again"
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(line, color = if (state is dev.eufyfix.app.Updates.State.Failed) C.bad else C.muted, fontSize = 13.5.sp, modifier = Modifier.weight(1f).padding(start = 28.dp))
        if (button != null) {
            Text(
                button, color = C.accent, fontSize = 14.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.clip(RoundedCornerShape(10.dp)).background(C.panel2).clickable {
                    when {
                        state !is dev.eufyfix.app.Updates.State.Available -> dev.eufyfix.app.Updates.check(context, asked = true)
                        // (The debug build can't take a release APK: it's signed with another key.)
                        debug -> context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(dev.eufyfix.app.Updates.RELEASES_PAGE)))
                        else -> dev.eufyfix.app.Updates.install(context)
                    }
                }.padding(horizontal = 14.dp, vertical = 8.dp),
            )
        }
    }
}

@Composable
internal fun Section(title: String, icon: androidx.compose.ui.graphics.vector.ImageVector? = null, content: @Composable () -> Unit) {
    Row(Modifier.padding(start = 6.dp, top = 18.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        if (icon != null) {
            androidx.compose.material3.Icon(icon, null, tint = C.muted, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(10.dp))
        }
        Text(title.uppercase(), color = C.muted, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 0.8.sp)
    }
    val shape = RoundedCornerShape(16.dp)
    Column(Modifier.fillMaxWidth().clip(shape).background(C.panel).border(1.dp, C.line, shape)) { content() }
}

@Composable
internal fun Divider() = androidx.compose.foundation.layout.Box(Modifier.fillMaxWidth().padding(start = 42.dp).height(1.dp).background(C.line))

@Composable
internal fun Toggle(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, sub: String?, on: Boolean, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(enabled = enabled) { onChange(!on) }.padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.material3.Icon(icon, null, tint = if (on && enabled) C.accent else C.muted, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            Text(title, color = if (enabled) C.text else C.muted, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            if (sub != null) Text(sub, color = C.muted, fontSize = 12.5.sp)
        }
        Spacer(Modifier.width(10.dp))
        androidx.compose.material3.Switch(
            on, onCheckedChange = onChange, enabled = enabled,
            colors = androidx.compose.material3.SwitchDefaults.colors(
                checkedThumbColor = androidx.compose.ui.graphics.Color.White, checkedTrackColor = C.accent,
                uncheckedThumbColor = C.muted, uncheckedTrackColor = C.panel2, uncheckedBorderColor = C.line,
            ),
        )
    }
}
