package dev.eufyfix.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.CameraState
import dev.eufyfix.core.api.ConnectStage
import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.LinkStats
import dev.eufyfix.core.api.SessionInfo
import dev.eufyfix.core.api.StationDetails
import dev.eufyfix.core.api.StorageDisk
import dev.eufyfix.core.api.StorageInfo
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

private val LOCAL = Color(0xFF39FF88) // the player's RouteBadge colours
private val REMOTE = Color(0xFF3DC8FF)

/**
 * A HomeBase's own page: everything the app can see about it, read-only (nothing here changes a setting).
 *  - the cloud's device record and params ([dev.eufyfix.core.api.EufyBackend.stationDetails]),
 *  - its storage, asked over P2P ([dev.eufyfix.core.api.EufyBackend.storageInfo]),
 *  - the live link: route, round trip, sessions, packets (polled every second),
 *  - the cameras on it (tap one for its live view).
 */
@Composable
fun HomeBaseScreen(model: AppModel, sn: String, onClose: () -> Unit, onOpenCamera: (sn: String, tab: String) -> Unit) {
    BackHandler(onBack = onClose)
    val home by model.home.collectAsStateWithLifecycle()
    val device = remember(home, sn) { home.others.firstOrNull { it.sn == sn } ?: home.cameras.firstOrNull { it.sn == sn } }
    val attached = remember(home, sn) {
        home.cameras.filter { it.stationSn == sn && it.sn != sn } + home.others.filter { it.stationSn == sn && it.sn != sn }
    }
    val scope = rememberCoroutineScope()

    var details by remember { mutableStateOf<StationDetails?>(null) }
    var detailsError by remember { mutableStateOf<String?>(null) }
    var storage by remember { mutableStateOf<StorageInfo?>(null) }
    var storageError by remember { mutableStateOf<String?>(null) }
    var storageLoading by remember { mutableStateOf(true) }
    var reload by remember { mutableIntStateOf(0) }

    LaunchedEffect(sn, reload) {
        if (reload > 0) try { model.backend.devices(refresh = true) } catch (_: Exception) {}
        runCatching { model.backend.stationDetails(sn) }
            .onSuccess { details = it; detailsError = if (it == null) "Not available" else null }
            .onFailure { detailsError = it.message ?: it.toString() }
    }
    LaunchedEffect(sn, reload) {
        storageLoading = true
        runCatching { model.backend.storageInfo(sn, fresh = reload > 0) }
            .onSuccess { storage = it; storageError = if (it == null) "Not available" else null }
            .onFailure { storageError = it.message ?: it.toString() }
        storageLoading = false
    }

    // The live link, every second (just reads what the open sessions already count).
    var route by remember { mutableStateOf<String?>(null) }
    var link by remember { mutableStateOf<LinkStats?>(null) }
    var sessions by remember { mutableStateOf<List<SessionInfo>>(emptyList()) }
    var stage by remember { mutableStateOf<ConnectStage?>(null) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    val rtt = remember { FloatArray(60) }
    var samples by remember { mutableIntStateOf(0) }
    LaunchedEffect(sn) {
        while (true) {
            val b = model.backend
            route = runCatching { b.route(sn) }.getOrNull()
            link = runCatching { b.linkStats(sn) }.getOrNull()
            sessions = runCatching { b.sessions(sn) }.getOrDefault(emptyList())
            stage = runCatching { b.connectStage(sn) }.getOrNull()
            now = System.currentTimeMillis()
            rtt[samples % rtt.size] = (link?.rttMs ?: 0).toFloat()
            samples++
            delay(1000)
        }
    }

    val facts = remember(details, device, sn) { HbFacts.of(sn, device, details) }

    Column(Modifier.fillMaxSize().background(C.bg).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onClose) { Icon(Ic.back, "Back", tint = C.text, modifier = Modifier.size(22.dp)) }
            Text("HomeBase", fontWeight = FontWeight.SemiBold, fontSize = 18.sp, color = C.text, modifier = Modifier.weight(1f))
            IconButton(onClick = { reload++ }) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
        }
        SelectionContainer {
            Column(
                Modifier.fillMaxSize().verticalScroll(rememberScrollState())
                    .wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 720.dp)
                    .padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 16.dp)
                    .insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)),
            ) {
                Header(facts, device?.name ?: details?.record?.get("device_name") ?: "HomeBase", route, stage, attached.count { it.kind == DeviceKind.CAMERA }, storage)
                detailsError?.let { Text("Couldn't load the cloud details: $it", color = C.bad, fontSize = 13.sp, modifier = Modifier.padding(top = 12.dp, start = 6.dp)) }

                if (facts.status.isNotEmpty()) Section("Status", Ic.pulse) { Rows(facts.status, homeBase = true) }

                Section("Connection", Ic.link) { ConnectionCard(route, link, sessions, stage, now, rtt, samples, attached) }

                Section("Storage", Ic.drive) {
                    StorageCard(storage, storageError, storageLoading) {
                        storageError = null
                        storageLoading = true
                        scope.launch {
                            runCatching { model.backend.storageInfo(sn, fresh = true) }
                                .onSuccess { storage = it; storageError = if (it == null) "Not available" else null }
                                .onFailure { storageError = it.message ?: it.toString() }
                            storageLoading = false
                        }
                    }
                }

                val network = facts.network + listOfNotNull(sessions.firstOrNull { it.peer != null }?.let { Fact("Reached at", it.peer!! + " (" + pathName(it.path) + ")") })
                if (network.isNotEmpty()) Section("Network", Ic.network) { Rows(network, homeBase = true) }

                if (facts.hardware.isNotEmpty()) Section("Hardware and firmware", Ic.chip) { Rows(facts.hardware, homeBase = true) }

                Section(if (attached.isEmpty()) "Devices on this HomeBase" else "Devices on this HomeBase (${attached.size})", Ic.cams) {
                    DisableSelection {
                        if (attached.isEmpty()) Text("None", color = C.muted, fontSize = 14.sp, modifier = Modifier.padding(14.dp))
                        attached.forEachIndexed { i, d ->
                            if (i > 0) RowDivider()
                            AttachedRow(d) { onOpenCamera(d.sn, if (d.state == CameraState.ON) "live" else "playback") }
                        }
                    }
                }

                Section("All info", Ic.list) { AllInfo(facts, storage) }
                Text(
                    "Read-only: this page shows what the eufy cloud and the HomeBase report; it changes nothing.",
                    color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(start = 6.dp, top = 14.dp),
                )
            }
        }
    }
}

// ---- header -----------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Header(f: HbFacts, name: String, route: String?, stage: ConnectStage?, cameras: Int, storage: StorageInfo?) {
    val shape = RoundedCornerShape(18.dp)
    Column(Modifier.fillMaxWidth().clip(shape).background(C.panel).border(1.dp, C.line, shape).padding(16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            val pic = devicePicture(f.model)
            if (pic != null) DevicePicture(pic, 72.dp)
            else Box(
                Modifier.size(52.dp).clip(RoundedCornerShape(14.dp)).background(Brush.linearGradient(listOf(Color(0xFF2A3140), Color(0xFF1B2029)))),
                contentAlignment = Alignment.Center,
            ) { Icon(Ic.base, null, tint = Color(0xFFCDD3DE), modifier = Modifier.size(28.dp)) }
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text(name, color = C.text, fontSize = 19.sp, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(modelLabel(f.model) ?: "HomeBase", color = C.muted, fontSize = 13.sp)
            }
            Spacer(Modifier.width(8.dp))
            DisableSelection { RouteChip(route) }
        }
        Spacer(Modifier.height(12.dp))
        val (text, color) = when {
            route == "local" -> "Online · connected over this network" to LOCAL
            route == "remote" -> "Online · connected over the internet, directly" to REMOTE
            route == "relay" -> "Online · connected through a eufy relay" to REMOTE
            stage != null && stage.stage != "closed" -> stageText(stage.stage) to C.warn
            else -> "Not connected right now" to C.muted
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(color))
            Spacer(Modifier.width(8.dp))
            Text(text, color = color, fontSize = 13.5.sp, fontWeight = FontWeight.Medium)
        }
        val chips = listOfNotNull(
            f.guard?.let { "Guard: $it" },
            if (cameras > 0) plural(cameras, "camera") else null,
            // The drive recordings go to (the hard drive when there is one), not the small built-in storage.
            (storage?.disks?.firstOrNull { it.kind == "hdd" } ?: storage?.disks?.firstOrNull())?.let { d -> d.freeMb?.let { "${size(it)} free" } },
            f.firmware?.let { "Firmware $it" },
        )
        if (chips.isNotEmpty()) {
            FlowRow(Modifier.padding(top = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                for (c in chips) Text(c, color = C.text, fontSize = 12.5.sp, modifier = Modifier.clip(RoundedCornerShape(8.dp)).background(C.panel2).padding(horizontal = 10.dp, vertical = 5.dp))
            }
        }
    }
}

/** Same look as the player's connection badge: local neon green, over the internet neon blue. */
@Composable
private fun RouteChip(route: String?) {
    if (route == null) {
        Text("Offline", color = C.muted, fontSize = 13.sp, fontWeight = FontWeight.Bold, modifier = Modifier.clip(RoundedCornerShape(12.dp)).background(C.panel2).padding(horizontal = 9.dp, vertical = 5.dp))
        return
    }
    val local = route == "local"
    val label = when (route) { "local" -> "Local"; "relay" -> "Relay"; else -> "Remote" }
    val tint = if (local) LOCAL else REMOTE
    Row(
        Modifier.background(tint.copy(alpha = 0.16f), RoundedCornerShape(12.dp)).border(1.dp, tint.copy(alpha = 0.55f), RoundedCornerShape(12.dp))
            .padding(horizontal = 9.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(if (local) Ic.home else Ic.globe, null, tint = tint, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(5.dp))
        Text(label, color = tint, fontSize = 13.sp, fontWeight = FontWeight.Bold)
    }
}

// ---- connection ---------------------------------------------------------------------------------------

@Composable
private fun ConnectionCard(route: String?, l: LinkStats?, sessions: List<SessionInfo>, stage: ConnectStage?, now: Long, rtt: FloatArray, samples: Int, attached: List<Device>) {
    val (path, tint) = when (route) {
        "local" -> "Local network (straight to the HomeBase)" to LOCAL
        "remote" -> "Internet, direct to the HomeBase" to REMOTE
        "relay" -> "Internet, through a eufy relay" to REMOTE
        else -> (if (stage != null && stage.stage != "closed") stageText(stage.stage) else "Not connected") to C.muted
    }
    Column(Modifier.padding(vertical = 4.dp)) {
        InfoRow("Path", path, tint, icon = if (route == "local") Ic.home else Ic.globe)
        InfoRow("Round trip", l?.rttMs?.let { "$it ms" } ?: "—", icon = Ic.timer)
        InfoRow("Sessions", l?.sessions?.toString() ?: "0", icon = Ic.link)
        InfoRow("Received", if (l == null) "—" else "${l.datagrams} packets · ${bytes(l.bytes)}", icon = IcX.download)
        InfoRow("Lost packets", l?.gaps?.toString() ?: "—", if ((l?.gaps ?: 0) > 0) C.warn else null, icon = Ic.alert)
        if (sessions.isNotEmpty()) InfoRow("Encryption", if (sessions.all { it.level2 }) "Level 2 (AES-GCM session key)" else if (sessions.any { it.level2 }) "Level 2 on ${sessions.count { it.level2 }} of ${sessions.size}" else "Level 1", icon = Ic.lock)
        RttGraph(rtt, samples, l?.rttMs, tint.takeIf { route != null } ?: REMOTE)
        for (s in sessions) {
            RowDivider()
            Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 8.dp)) {
                Text(sessionName(s.label, attached), color = C.text, fontSize = 13.5.sp, fontWeight = FontWeight.Medium)
                val up = if (s.connectedAtMs > 0) "up ${duration(now - s.connectedAtMs)}" else "connecting"
                Text(
                    listOfNotNull(pathName(s.path), s.peer, s.rttMs?.let { "$it ms" }, up, bytes(s.bytes), if (s.gaps > 0) "${s.gaps} lost" else null).joinToString(" · "),
                    color = C.muted, fontSize = 12.5.sp,
                )
            }
        }
    }
}

@Composable
private fun RttGraph(data: FloatArray, count: Int, current: Int?, color: Color) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp)) {
        Row {
            Text("Round trip, last minute", color = C.muted, fontSize = 12.sp, modifier = Modifier.weight(1f))
            Text(current?.let { "$it ms" } ?: "—", color = color, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
        }
        Canvas(Modifier.fillMaxWidth().height(40.dp).padding(top = 4.dp)) {
            val n = data.size
            val shown = minOf(count, n)
            drawRoundRect(Color(0x10FFFFFF), cornerRadius = CornerRadius(6f, 6f))
            if (shown < 2) return@Canvas
            var peak = 0f
            for (k in 0 until shown) peak = maxOf(peak, data[(count - shown + k) % n])
            if (peak <= 0f) return@Canvas
            val dx = size.width / (n - 1)
            val line = Path()
            val fill = Path()
            for (k in 0 until shown) {
                val v = data[(count - shown + k) % n]
                val x = size.width - (shown - 1 - k) * dx
                val y = size.height - (v / peak) * (size.height - 3f)
                if (k == 0) { line.moveTo(x, y); fill.moveTo(x, size.height); fill.lineTo(x, y) } else { line.lineTo(x, y); fill.lineTo(x, y) }
            }
            fill.lineTo(size.width, size.height)
            fill.close()
            drawPath(fill, color.copy(alpha = 0.16f))
            drawPath(line, color, style = Stroke(width = 1.6.dp.toPx()))
        }
    }
}

// ---- storage --------------------------------------------------------------------------------------------

@Composable
private fun StorageCard(storage: StorageInfo?, error: String?, loading: Boolean, onRetry: () -> Unit) {
    Column(Modifier.animateContentSize()) {
        when {
            storage != null && storage.disks.isNotEmpty() -> storage.disks.forEachIndexed { i, d ->
                if (i > 0) RowDivider()
                Disk(d)
            }
            loading -> Row(Modifier.padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(16.dp), color = C.accent, strokeWidth = 2.dp)
                Spacer(Modifier.width(10.dp))
                Text("Asking the HomeBase…", color = C.muted, fontSize = 14.sp)
            }
            storage != null -> Text("The HomeBase reported no storage.", color = C.muted, fontSize = 14.sp, modifier = Modifier.padding(14.dp))
            else -> Column(Modifier.padding(14.dp)) {
                Text("Couldn't read the storage: ${error ?: "no answer"}", color = C.muted, fontSize = 13.5.sp)
                DisableSelection {
                    Text(
                        "Try again", color = C.accent, fontSize = 14.sp, fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(top = 6.dp).clip(RoundedCornerShape(8.dp)).clickable(onClick = onRetry).padding(vertical = 4.dp, horizontal = 2.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun Disk(d: StorageDisk) {
    val title = when (d.kind) { "emmc" -> "Built-in storage (eMMC)"; "hdd" -> "Hard drive"; else -> "Removable drive" }
    val total = d.totalMb ?: 0.0
    val sys = (d.systemMb ?: 0.0).coerceAtLeast(0.0)
    val free = (d.freeMb ?: 0.0).coerceAtLeast(0.0)
    val video = (d.videoMb ?: (total - sys - free)).coerceAtLeast(0.0)
    Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(Ic.drive, null, tint = C.muted, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(10.dp)) // the title lines up with the Health / status labels below
            Text(title, color = C.text, fontSize = 15.sp, fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f))
            Text(if (total > 0) "${size(free)} free of ${size(total)}" else "", color = C.muted, fontSize = 13.sp)
        }
        d.model?.let { Text(it, color = C.muted, fontSize = 12.5.sp) }
        if (total > 0) {
            Canvas(Modifier.fillMaxWidth().height(10.dp).padding(top = 0.dp).padding(vertical = 0.dp).clip(RoundedCornerShape(5.dp))) {
                drawRect(C.panel2)
                val w = size.width
                val vw = (video / total).toFloat().coerceIn(0f, 1f) * w
                val sw = (sys / total).toFloat().coerceIn(0f, 1f) * w
                drawRect(C.accent, size = Size(vw, size.height))
                drawRect(Color(0xFF59606E), topLeft = Offset(vw, 0f), size = Size(minOf(sw, w - vw), size.height))
            }
            Spacer(Modifier.height(8.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                Legend(C.accent, "Recordings ${size(video)}")
                if (sys > 0) Legend(Color(0xFF59606E), "System ${size(sys)}")
                Legend(C.panel2, "Free ${size(free)}")
            }
        }
        Spacer(Modifier.height(6.dp))
        d.health?.let { h -> MiniRow("Health", if (h in 0..2) "No problems reported" else "Needs attention ($h)", if (h in 0..2) C.ok else C.warn, Ic.pulse) }
        d.partedStatus?.let { MiniRow("Drive status", partedName(it), icon = Ic.drive) }
        d.workStatus?.takeIf { it != 0 }?.let { MiniRow("Work status", it.toString(), icon = Ic.drive) }
    }
}

@Composable
private fun Legend(color: Color, text: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(color).border(1.dp, C.line, CircleShape))
        Spacer(Modifier.width(5.dp))
        Text(text, color = C.muted, fontSize = 12.sp)
    }
}

@Composable
private fun MiniRow(label: String, value: String, color: Color? = null, icon: androidx.compose.ui.graphics.vector.ImageVector? = null) {
    Row(Modifier.fillMaxWidth().padding(vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
        InfoIcon(icon, icon != null)
        Text(label, color = C.muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
        Text(value, color = color ?: C.text, fontSize = 13.sp)
    }
}

// ---- attached devices -----------------------------------------------------------------------------------

@Composable
private fun AttachedRow(d: Device, onOpen: () -> Unit) {
    val camera = d.kind == DeviceKind.CAMERA
    Row(
        Modifier.fillMaxWidth().then(if (camera) Modifier.clickable(onClick = onOpen) else Modifier).padding(horizontal = 14.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val pic = devicePicture(d.model)
        if (pic != null) DevicePicture(pic, 40.dp)
        else Box(Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(C.panel2), contentAlignment = Alignment.Center) {
            Icon(if (camera) Ic.cams else if (d.kind == DeviceKind.LOCK) Ic.lock else Ic.base, null, tint = Color(0xFFB9C0CD), modifier = Modifier.size(19.dp))
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (camera) {
                    Box(Modifier.size(7.dp).clip(CircleShape).background(when (d.state) { CameraState.ON -> C.ok; CameraState.OFF -> Color(0xFF59606E); CameraState.OFFLINE -> C.bad }))
                    Spacer(Modifier.width(7.dp))
                }
                Text(d.name, color = C.text, fontSize = 14.5.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            val state = if (!camera) null else when (d.state) { CameraState.ON -> null; CameraState.OFF -> "switched off"; CameraState.OFFLINE -> "offline" }
            Text(
                listOfNotNull(d.model, d.channel?.let { "channel $it" }, d.battery?.let { "$it%" }, d.wifiRssi?.takeIf { it > -100 }?.let { "$it dBm" }, state).joinToString(" · "),
                color = C.muted, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
        if (camera) {
            Text(if (d.state == CameraState.ON) "Live" else "Recordings", color = C.accent, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            Icon(Ic.right, null, tint = C.muted, modifier = Modifier.size(18.dp))
        }
    }
}

// ---- all info -------------------------------------------------------------------------------------------

@Composable
private fun AllInfo(f: HbFacts, storage: StorageInfo?) {
    var open by rememberSaveable { mutableStateOf(false) }
    val count = f.rawParams.size + f.rawRecord.size + (storage?.raw?.size ?: 0)
    Column(Modifier.animateContentSize()) {
        DisableSelection {
            Row(
                Modifier.fillMaxWidth().clickable { open = !open }.padding(horizontal = 14.dp, vertical = 13.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Ic.list, null, tint = C.muted, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(10.dp))
                Column(Modifier.weight(1f)) {
                    Text(if (open) "Hide the rest" else "Show everything else", color = C.text, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                    Text("$count more fields from the cloud and the HomeBase", color = C.muted, fontSize = 12.5.sp)
                }
                Icon(if (open) Ic.up else Ic.down, null, tint = C.muted, modifier = Modifier.size(18.dp))
            }
        }
        if (open) {
            if (f.rawParams.isNotEmpty()) {
                SubHead("Cloud params", Ic.cloud)
                Rows(f.rawParams, mono = true)
            }
            if (f.rawRecord.isNotEmpty()) {
                SubHead("Device record", Ic.list)
                Rows(f.rawRecord, mono = true)
            }
            if (!storage?.raw.isNullOrEmpty()) {
                SubHead("Storage answer", Ic.drive)
                Rows(storage.raw.map { (k, v) -> Fact(k, v) }, mono = true)
            }
            Text(
                "Passwords, keys, P2P ids and account details are never shown.",
                color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
            )
        }
    }
}

@Composable
internal fun SubHead(text: String, icon: androidx.compose.ui.graphics.vector.ImageVector? = null) {
    RowDivider()
    Row(Modifier.padding(start = 14.dp, top = 12.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically) {
        if (icon != null) {
            Icon(icon, null, tint = C.muted, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(10.dp))
        }
        Text(text.uppercase(), color = C.muted, fontSize = 11.5.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 0.6.sp)
    }
}

// ---- rows -------------------------------------------------------------------------------------------------

internal class Fact(val label: String, val value: String, val color: Color? = null)

@Composable
internal fun Rows(rows: List<Fact>, mono: Boolean = false, homeBase: Boolean = false) {
    // Icons by label (none on the raw mono rows); a card with any keeps the slot on every row so the labels line up.
    val icons = if (mono) null else rows.map { Ic.factIcon(it.label, it.value, homeBase) }
    val slot = icons?.any { it != null } == true
    Column(Modifier.padding(vertical = 4.dp)) {
        rows.forEachIndexed { i, r -> InfoRow(r.label, r.value, r.color, mono, icons?.get(i), slot) }
    }
}

@Composable
internal fun InfoRow(label: String, value: String, color: Color? = null, mono: Boolean = false, icon: androidx.compose.ui.graphics.vector.ImageVector? = null, iconSlot: Boolean = icon != null) {
    // Long values (JSON) go under the label; short ones sit on the right.
    if (value.length > 42) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                InfoIcon(icon, iconSlot)
                Text(label, color = C.muted, fontSize = 13.sp)
            }
            Text(value, color = color ?: C.text, fontSize = if (mono) 12.sp else 13.5.sp, fontFamily = if (mono) FontFamily.Monospace else null, modifier = Modifier.padding(start = if (iconSlot) 28.dp else 0.dp, top = 2.dp))
        }
        return
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp), verticalAlignment = Alignment.Top) {
        Row(Modifier.weight(1f).padding(end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            InfoIcon(icon, iconSlot)
            Text(label, color = C.muted, fontSize = 13.5.sp)
        }
        Text(value, color = color ?: C.text, fontSize = 13.5.sp, fontWeight = FontWeight.Medium, textAlign = TextAlign.End, fontFamily = if (mono) FontFamily.Monospace else null, modifier = Modifier.weight(1.3f, fill = false))
    }
}

/** An info row's 18 dp icon and its gap; with [slot] and no icon, just the space (so the labels line up). */
@Composable
private fun InfoIcon(icon: androidx.compose.ui.graphics.vector.ImageVector?, slot: Boolean) {
    if (!slot) return
    if (icon != null) Icon(icon, null, tint = C.muted, modifier = Modifier.size(18.dp)) else Spacer(Modifier.width(18.dp))
    Spacer(Modifier.width(10.dp))
}

@Composable
internal fun RowDivider() = Box(Modifier.fillMaxWidth().padding(horizontal = 14.dp).height(1.dp).background(C.line))

// ---- what the record and params say -----------------------------------------------------------------

/** The cloud facts sorted into the page's cards; whatever no card uses goes to "All info". */
internal class HbFacts(
    val model: String?,
    val modelName: String?,
    val guard: String?,
    val firmware: String?,
    val status: List<Fact>,
    val network: List<Fact>,
    val hardware: List<Fact>,
    val rawParams: List<Fact>,
    val rawRecord: List<Fact>,
) {
    companion object {
        fun of(sn: String, device: Device?, d: StationDetails?): HbFacts {
            val usedP = HashSet<Int>()
            val usedR = HashSet<String>()
            val params = d?.params?.associateBy { it.id } ?: emptyMap()
            fun p(id: Int): String? = params[id]?.value?.takeIf { it.isNotBlank() }?.also { usedP += id }
            fun r(vararg keys: String): String? = keys.firstNotNullOfOrNull { k -> d?.record?.get(k)?.takeIf { it.isNotBlank() }?.also { usedR += k } }
            fun MutableList<Fact>.add(label: String, value: String?, color: Color? = null) { if (value != null) add(Fact(label, value, color)) }

            r("device_name", "device_sn")
            val model = r("device_model") ?: device?.model?.takeIf { it.isNotEmpty() }
            val guardRaw = p(1224)
            val guard = guardRaw?.let { guardName(it) }
            val firmware = r("main_sw_version")

            val status = mutableListOf<Fact>()
            status.add("Guard mode", guard)
            status.add("Current mode", p(1151)?.let { guardName(it) })
            status.add("Alarm tone", p(1281)?.let { "Tone $it" })
            status.add("Alarm volume", p(1508))
            status.add("Prompt volume", p(1292))
            status.add("Cloud connection", p(1182)?.let { yesNo(it, "Connected", "Not connected") })
            status.add("Firmware update", updateText(r("needUpdate", "need_update"), p(1133)))
            status.add("Time zone", (r("time_zone") ?: p(1215))?.substringBefore('|')?.substringBefore(','))
            status.add("Added to the account", r("create_time")?.takeIf { (it.toLongOrNull() ?: 1) > 0 }?.let { date(it) })
            status.add("Cloud record updated", r("update_time")?.takeIf { (it.toLongOrNull() ?: 1) > 0 }?.let { date(it) })
            status.add("Bound", r("bind_time")?.let { date(it) })

            val network = mutableListOf<Fact>()
            network.add("LAN address", d?.lanIp)
            network.add("IP address (reported)", p(1176))
            network.add("Local IP (record)", r("local_ip"))
            network.add("IP address (record)", r("ip_addr"))
            val hbWifi = p(1264)
            network.add("Wi-Fi network", r("wifi_ssid") ?: p(6200) ?: hbWifi?.let { Regex("\"ssid\"\\s*:\\s*\"([^\"]*)\"").find(it)?.groupValues?.get(1) })
            network.add("Wi-Fi signal", (p(1142) ?: p(1141))?.let { "$it dBm" })
            network.add("WAN mode", p(1265))
            network.add("Wi-Fi MAC", r("wifi_mac", "station_conn.wifi_mac"))
            network.add("Sub-GHz radio MAC", r("sub1g_mac"))
            network.add("Bluetooth MAC", r("bt_mac", "station_conn.bt_mac"))

            val hardware = mutableListOf<Fact>()
            hardware.add("Model", modelLabel(model))
            hardware.add("Serial number", d?.sn ?: sn)
            hardware.add("Firmware", firmware)
            hardware.add("Firmware released", r("main_sw_time")?.let { date(it) })
            hardware.add("Secondary firmware", r("sec_sw_version"))
            hardware.add("Secondary firmware released", r("sec_sw_time")?.let { date(it) })
            hardware.add("System version", p(7013))
            for (id in listOf(1074, 5006, 5007, 5008, 5009, 5010, 5011, 5012)) hardware.add("Version ($id)", p(id))
            hardware.add("Hardware version", r("main_hw_version", "station_conn.main_hw_version"))
            hardware.add("Secondary hardware", r("sec_hw_version"))
            hardware.add("Device type", r("device_type"))
            hardware.add("SKU", r("sku_number"))
            hardware.add("Lot", r("lot_number"))
            hardware.add("Cloud device id", r("device_id"))

            val rawParams = d?.params.orEmpty().filter { it.id !in usedP }.map { sp ->
                Fact(listOfNotNull(sp.name, "#${sp.id}").joinToString(" "), sp.value + (sp.updatedSec?.let { "  (${date(it.toString())})" } ?: ""))
            }
            val rawRecord = d?.record.orEmpty().filterKeys { it !in usedR }.map { (k, v) -> Fact(k, if (k.endsWith("_time") && v.all { it.isDigit() }) "$v (${date(v)})" else v) }
            return HbFacts(model, modelName(model), guard, firmware, status, network, hardware, rawParams, rawRecord)
        }
    }
}

/** eufy guard modes (the station's 1224 / 1151 values). */
private fun guardName(v: String): String = when (v.trim()) {
    "0" -> "Away"
    "1" -> "Home"
    "2" -> "Schedule"
    "3" -> "Custom 1"
    "4" -> "Custom 2"
    "5" -> "Custom 3"
    "6" -> "Off"
    "47" -> "Geofencing"
    "63" -> "Disarmed"
    else -> "Mode $v"
}

/** The cloud's `needUpdate` and the HomeBase's own report (param 1133 for itself, 1134 for a camera): either can say so. */
internal fun updateText(vararg vs: String?): String? {
    val got = vs.filterNotNull()
    return if (got.isEmpty()) null else if (got.any { yesNo(it, "1", "0") == "1" }) "Available" else "Up to date"
}

internal fun yesNo(v: String, yes: String = "Yes", no: String = "No"): String = when (v.trim().lowercase()) {
    "1", "true" -> yes
    "0", "false" -> no
    else -> v
}

private val DATE = DateTimeFormatter.ofPattern("d MMM yyyy, HH:mm", Locale.getDefault())

/** Epoch seconds (or ms) as a local date; other text as is. */
internal fun date(v: String): String {
    val n = v.trim().toLongOrNull() ?: return v
    if (n <= 0) return v
    val ms = if (n > 100_000_000_000L) n else n * 1000
    return runCatching { DATE.format(Instant.ofEpochMilli(ms).atZone(ZoneId.systemDefault())) }.getOrDefault(v)
}

private fun partedName(s: Int) = when (s) {
    0 -> "No drive"
    1 -> "Ready"
    2 -> "Formatting"
    3 -> "Not partitioned"
    4 -> "Not an eufy drive"
    5 -> "Not formatted"
    6 -> "Another user's drive"
    7 -> "Bad"
    8 -> "Waiting for network"
    9 -> "Partitioned"
    10 -> "Mounting"
    else -> "Status $s"
}

private fun stageText(stage: String) = when (stage) {
    "looking" -> "Connecting · looking for the HomeBase"
    "punching" -> "Connecting · trying a direct path"
    "relay" -> "Connecting · through a eufy relay"
    "securing" -> "Connecting · securing the session"
    "connected" -> "Connected"
    else -> "Not connected"
}

internal fun pathName(p: String?) = when (p) { "LAN" -> "local network"; "direct" -> "internet, direct"; "relay" -> "eufy relay"; else -> "connecting" }

/** "1a2b/ctl" → "Control", "3c4d/live" → "Live view · Front door" (the label starts with the serial's last 4). */
private fun sessionName(label: String, attached: List<Device>): String {
    val kind = label.substringAfter('/', "")
    val what = when (kind) {
        "", "ctl" -> "Control"
        "live" -> "Live view"
        "spare" -> "Standby, ready for the next stream"
        else -> kind.replaceFirstChar { it.uppercase() }
    }
    val tail = label.substringBefore('/')
    val cam = attached.firstOrNull { it.sn.endsWith(tail) }?.name
    return if (cam != null) "$what · $cam" else what
}

/** MB (as the station counts) as MB / GB / TB. */
private fun size(mb: Double): String = when {
    mb >= 1024.0 * 1024 -> "%.2f TB".format(mb / 1024 / 1024)
    mb >= 1024 -> "%.1f GB".format(mb / 1024)
    else -> "%.0f MB".format(mb)
}

private fun bytes(b: Long): String = when {
    b >= 1_000_000_000 -> "%.2f GB".format(b / 1e9)
    b >= 1_000_000 -> "%.1f MB".format(b / 1e6)
    else -> "%.0f KB".format(b / 1e3)
}

private fun duration(ms: Long): String {
    val s = (ms / 1000).coerceAtLeast(0)
    return when {
        s < 60 -> "${s}s"
        s < 3600 -> "${s / 60}m ${s % 60}s"
        else -> "${s / 3600}h ${s / 60 % 60}m"
    }
}
