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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.backend.Backends

@Composable
fun SettingsScreen(model: AppModel, onClose: () -> Unit) {
    val s = model.settings
    var mode by remember { mutableStateOf(s.mode) }
    var url by remember { mutableStateOf(s.serverUrl) }
    fun save() {
        s.mode = mode
        s.serverUrl = url.trim()
        model.reconnect()
        onClose()
    }
    BackHandler(onBack = onClose)
    Column(Modifier.fillMaxSize().background(C.bg).windowInsetsPadding(WindowInsets.safeDrawing).padding(16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            RoundIcon(Ic.back, "Back", plain = true, onClick = onClose)
            Text("Settings", style = androidx.compose.material3.MaterialTheme.typography.titleLarge, color = C.text)
        }
        Spacer(Modifier.height(16.dp))
        Text("Connection", fontWeight = FontWeight.SemiBold, color = C.text)
        Spacer(Modifier.height(8.dp))
        Option("Direct", "This phone talks to eufy and your HomeBase itself. Fastest; no PC needed.", mode == "direct", enabled = Backends.directAvailable) { mode = "direct" }
        Spacer(Modifier.height(8.dp))
        Option("eufy-fix server", "Use the eufy-fix server on your PC.", mode == "server") { mode = "server" }
        if (mode == "server") {
            Spacer(Modifier.height(10.dp))
            OutlinedTextField(url, { url = it }, label = { Text("Server address") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            Text("From the Android emulator the PC is http://10.0.2.2:8080.", color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(top = 4.dp))
        }
        if (s.mode == "direct" && Backends.directAvailable) {
            Spacer(Modifier.height(14.dp))
            Text("Sign out of eufy", color = C.bad, fontSize = 14.sp, modifier = Modifier.clickable { model.signOut(); onClose() }.padding(vertical = 6.dp))
        }
        Spacer(Modifier.height(20.dp))
        Text(
            "Save",
            color = androidx.compose.ui.graphics.Color.White,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clip(RoundedCornerShape(10.dp)).background(C.accent).clickable { save() }.padding(horizontal = 22.dp, vertical = 11.dp),
        )
    }
}

@Composable
private fun Option(title: String, sub: String, on: Boolean, enabled: Boolean = true, onClick: () -> Unit) {
    val shape = RoundedCornerShape(12.dp)
    Row(
        Modifier.fillMaxWidth().clip(shape).background(C.panel).border(1.dp, if (on) C.accent else C.line, shape).clickable(enabled = enabled, onClick = onClick).padding(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.foundation.layout.Box(Modifier.size(18.dp).clip(CircleShape).border(2.dp, if (on) C.accent else C.muted, CircleShape).padding(4.dp).clip(CircleShape).background(if (on) C.accent else androidx.compose.ui.graphics.Color.Transparent))
        Spacer(Modifier.width(12.dp))
        Column {
            Text(title + if (!enabled) " (not available yet)" else "", fontWeight = FontWeight.SemiBold, color = if (enabled) C.text else C.muted)
            Text(sub, color = C.muted, fontSize = 12.5.sp)
        }
    }
}

/** The Settings tab: grouped cards, like the rest of the app. */
@Composable
fun SettingsPage(model: AppModel) {
    val s = model.settings
    var mode by remember { mutableStateOf(s.mode) }
    var url by remember { mutableStateOf(s.serverUrl) }
    var savedMode by remember { mutableStateOf(s.mode) }
    var savedUrl by remember { mutableStateOf(s.serverUrl) }
    var sound by remember { mutableStateOf(!s.muted) }
    val context = androidx.compose.ui.platform.LocalContext.current
    val version = remember {
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull() ?: "?"
    }
    Column(
        Modifier.fillMaxSize().background(C.bg)
            .windowInsetsPadding(WindowInsets.safeDrawing.only(androidx.compose.foundation.layout.WindowInsetsSides.Top + androidx.compose.foundation.layout.WindowInsetsSides.Horizontal)),
    ) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("Settings", fontWeight = FontWeight.SemiBold, fontSize = 20.sp, color = C.text)
        }
        Column(
            Modifier.fillMaxSize().verticalScroll(androidx.compose.foundation.rememberScrollState())
                .wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 720.dp)
                .padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 16.dp + LocalBottomClearance.current),
        ) {
            Section("Connection") {
                Choice(Ic.globe, "Direct", "This phone talks to eufy and your HomeBase itself. No PC needed.", mode == "direct", Backends.directAvailable) { mode = "direct" }
                Divider()
                Choice(Ic.base, "eufy-fix server", "Use the eufy-fix server on your PC.", mode == "server") { mode = "server" }
                if (mode == "server") {
                    OutlinedTextField(
                        url, { url = it }, label = { Text("Server address") }, singleLine = true,
                        modifier = Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, bottom = 12.dp),
                    )
                }
                if (mode != savedMode || (mode == "server" && url.trim() != savedUrl)) {
                    Row(Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, bottom = 14.dp)) {
                        Spacer(Modifier.weight(1f))
                        Text(
                            "Apply", color = androidx.compose.ui.graphics.Color.White, fontWeight = FontWeight.SemiBold, fontSize = 14.sp,
                            modifier = Modifier.clip(RoundedCornerShape(10.dp)).background(C.accent).clickable {
                                s.mode = mode; s.serverUrl = url.trim()
                                savedMode = mode; savedUrl = url.trim()
                                model.reconnect()
                            }.padding(horizontal = 18.dp, vertical = 9.dp),
                        )
                    }
                }
            }
            NotificationSettings(model, Modifier)
            Section("Live and playback") {
                Toggle(Ic.sound, "Start with sound", "Play camera audio as soon as a stream starts.", sound) { sound = it; s.muted = !it }
            }
            if (savedMode == "direct" && Backends.directAvailable) Section("Account") {
                Row(
                    Modifier.fillMaxWidth().clickable { model.signOut() }.padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    androidx.compose.material3.Icon(Ic.lock, null, tint = C.bad, modifier = Modifier.size(20.dp))
                    Spacer(Modifier.width(14.dp))
                    Text("Sign out of eufy", color = C.bad, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                }
            }
            Section("About") {
                Row(Modifier.fillMaxWidth().padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text("eufy-fix for Android", color = C.text, fontSize = 15.sp, modifier = Modifier.weight(1f))
                    Text("Version $version", color = C.muted, fontSize = 13.sp)
                }
            }
        }
    }
}

/** Notification settings (filled in once notifications exist). */
@Composable
internal fun NotificationSettings(model: AppModel, modifier: Modifier) {}

@Composable
internal fun Section(title: String, content: @Composable () -> Unit) {
    Text(
        title.uppercase(), color = C.muted, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 0.8.sp,
        modifier = Modifier.padding(start = 6.dp, top = 18.dp, bottom = 8.dp),
    )
    val shape = RoundedCornerShape(16.dp)
    Column(Modifier.fillMaxWidth().clip(shape).background(C.panel).border(1.dp, C.line, shape)) { content() }
}

@Composable
internal fun Divider() = androidx.compose.foundation.layout.Box(Modifier.fillMaxWidth().padding(start = 48.dp).height(1.dp).background(C.line))

@Composable
private fun Choice(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, sub: String, on: Boolean, enabled: Boolean = true, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(enabled = enabled, onClick = onClick).padding(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.material3.Icon(icon, null, tint = if (on) C.accent else C.muted, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(title + if (!enabled) " (not available)" else "", color = if (enabled) C.text else C.muted, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            Text(sub, color = C.muted, fontSize = 12.5.sp)
        }
        Spacer(Modifier.width(10.dp))
        androidx.compose.foundation.layout.Box(
            Modifier.size(20.dp).clip(CircleShape).border(2.dp, if (on) C.accent else C.muted, CircleShape).padding(5.dp).clip(CircleShape)
                .background(if (on) C.accent else androidx.compose.ui.graphics.Color.Transparent),
        )
    }
}

@Composable
internal fun Toggle(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, sub: String?, on: Boolean, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(enabled = enabled) { onChange(!on) }.padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.material3.Icon(icon, null, tint = if (on && enabled) C.accent else C.muted, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(14.dp))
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
