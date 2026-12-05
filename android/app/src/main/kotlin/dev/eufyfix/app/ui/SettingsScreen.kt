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
