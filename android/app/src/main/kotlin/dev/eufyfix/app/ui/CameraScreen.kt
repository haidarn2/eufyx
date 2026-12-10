package dev.eufyfix.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.Image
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
import androidx.compose.foundation.layout.aspectRatio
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
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.CameraState
import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.StationDetails

/**
 * A camera's page (tap its name on the home card): the picture, what state it's in, how it's connected, its
 * hardware and firmware, every reading and setting the cloud and the HomeBase report, renaming it, and its settings,
 * notification snooze and (S4) Wi-Fi signal test ([CameraSettingsSections]). Everything else on the page is read-only.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun CameraScreen(model: AppModel, sn: String, onClose: () -> Unit, onOpen: (String) -> Unit) {
    BackHandler(onBack = onClose)
    val home by model.home.collectAsStateWithLifecycle()
    val device = remember(home, sn) { home.cameras.firstOrNull { it.sn == sn } ?: home.others.firstOrNull { it.sn == sn } }
    val station = remember(home, device) { device?.stationSn?.let { st -> home.others.firstOrNull { it.sn == st } } }
    val pic = home.pictures[sn]

    var details by remember { mutableStateOf<StationDetails?>(null) }
    var detailsError by remember { mutableStateOf<String?>(null) }
    var reload by remember { mutableIntStateOf(0) }
    var route by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(sn, reload) {
        if (reload > 0) runCatching { model.backend.devices(refresh = true) }
        runCatching { model.backend.deviceDetails(sn) }
            .onSuccess { details = it; detailsError = if (it == null) "Not available" else null }
            .onFailure { detailsError = it.message ?: it.toString() }
    }
    LaunchedEffect(sn) {
        while (true) {
            route = runCatching { model.backend.route(sn) }.getOrNull()
            kotlinx.coroutines.delay(2_000)
        }
    }
    var renaming by rememberSaveable { mutableStateOf(false) }

    val facts = remember(details, device, sn) { CamFacts.of(sn, device, details) }
    val name = device?.name ?: details?.record?.get("device_name") ?: "Camera"

    Column(Modifier.fillMaxSize().background(C.bg).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onClose) { Icon(Ic.back, "Back", tint = C.text, modifier = Modifier.size(22.dp)) }
            Text("Camera", fontWeight = FontWeight.SemiBold, fontSize = 18.sp, color = C.text, modifier = Modifier.weight(1f))
            IconButton(onClick = { reload++ }) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
        }
        SelectionContainer {
            Column(
                Modifier.fillMaxSize().verticalScroll(rememberScrollState())
                    .wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 720.dp)
                    .padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 16.dp)
                    .insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)),
            ) {
                DisableSelection { Header(device, name, facts, pic, onRename = { renaming = true }, onOpen = onOpen) }
                detailsError?.let { Text("Couldn't load the cloud details: $it", color = C.bad, fontSize = 13.sp, modifier = Modifier.padding(top = 12.dp, start = 6.dp)) }

                if (facts.status.isNotEmpty()) Section("Status", Ic.pulse) { Rows(facts.status) }

                Section("Connection", Ic.link) {
                    Rows(
                        listOfNotNull(
                            Fact("Reached", when (route) { "local" -> "On your home network"; "remote" -> "Over the internet"; "relay" -> "Through a eufy relay"; else -> "Not connected right now" }),
                            device?.channel?.let { Fact("Channel on the HomeBase", it.toString()) },
                        ) + facts.network,
                    )
                    if (station != null) {
                        RowDivider()
                        DisableSelection {
                            Row(
                                Modifier.fillMaxWidth().clickable { onOpen("homebase") }.padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                val basePic = devicePicture(station.model)
                                if (basePic != null) DevicePicture(basePic, 28.dp)
                                else Icon(Ic.base, null, tint = C.muted, modifier = Modifier.size(18.dp))
                                Spacer(Modifier.width(10.dp))
                                Column(Modifier.weight(1f)) {
                                    Text(station.name, color = C.text, fontSize = 14.5.sp, fontWeight = FontWeight.Medium)
                                    Text("The HomeBase it records to", color = C.muted, fontSize = 12.5.sp)
                                }
                                Icon(Ic.right, null, tint = C.muted, modifier = Modifier.size(18.dp))
                            }
                        }
                    }
                }

                // Detection · Recording · Indicators · Notifications (+ snooze) and the S4's signal test: changeable.
                DisableSelection { CameraSettingsSections(model, sn, reload, onZones = { onOpen("zones") }) }

                if (facts.hardware.isNotEmpty()) Section("Hardware and firmware", Ic.chip) { Rows(facts.hardware) }
                if (facts.readings.isNotEmpty()) Section("Readings and settings", Ic.stats) { Rows(facts.readings) }
                Section("All info", Ic.list) { CamAllInfo(facts) }
                Text(
                    "The name and the settings above can be changed here; the rest shows what the camera, the HomeBase and the eufy cloud report.",
                    color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(start = 6.dp, top = 14.dp),
                )
            }
        }
    }

    if (renaming) RenameDialog(model, sn, name) { renaming = false }
}

// ---- header -----------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Header(device: Device?, name: String, f: CamFacts, pic: dev.eufyfix.app.CardPicture?, onRename: () -> Unit, onOpen: (String) -> Unit) {
    val shape = RoundedCornerShape(18.dp)
    val state = device?.state
    Column(Modifier.fillMaxWidth().clip(shape).background(C.panel).border(1.dp, C.line, shape)) {
        Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f).background(Color(0xFF0A0B0E))) {
            if (pic != null) Image(
                pic.image, null, contentScale = ContentScale.Crop, alignment = Alignment.TopCenter,
                alpha = if (state == CameraState.ON) 1f else 0.55f, modifier = Modifier.fillMaxSize(),
            )
            Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(70.dp).background(Brush.verticalGradient(listOf(Color.Transparent, Color(0xB3000000)))))
            Row(Modifier.align(Alignment.BottomStart).padding(12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (state == CameraState.ON) ActionChip(Ic.live, "Live", primary = true) { onOpen("live") }
                if (state != CameraState.ON) ActionChip(Ic.history, "Playback") { onOpen("playback") }
                ActionChip(Ic.bell, "Events") { onOpen("events") }
            }
        }
        val devPic = devicePicture(f.model ?: device?.model)
        Row(Modifier.padding(start = if (devPic != null) 12.dp else 0.dp), verticalAlignment = Alignment.CenterVertically) {
        if (devPic != null) DevicePicture(devPic, 80.dp, Modifier.padding(vertical = 10.dp))
        Column(Modifier.weight(1f).padding(start = if (devPic != null) 8.dp else 16.dp, end = 8.dp, top = 12.dp, bottom = 14.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(8.dp).clip(CircleShape).background(when (state) { CameraState.ON -> C.ok; CameraState.OFFLINE -> C.bad; else -> Color(0xFF59606E) }))
                Spacer(Modifier.width(9.dp))
                Text(name, color = C.text, fontSize = 21.sp, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                IconButton(onClick = onRename, enabled = device != null) { Icon(Ic.edit, "Rename", tint = C.muted, modifier = Modifier.size(19.dp)) }
            }
            Text(
                listOfNotNull(modelLabel(f.model), when (state) { CameraState.ON -> "On"; CameraState.OFF -> "Switched off"; CameraState.OFFLINE -> "Offline"; null -> null }).joinToString(" · "),
                color = C.muted, fontSize = 13.5.sp, modifier = Modifier.padding(start = 17.dp),
            )
            FlowRow(Modifier.padding(start = 17.dp, top = 10.dp, end = 8.dp), horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (state == CameraState.OFFLINE) Row(verticalAlignment = Alignment.CenterVertically) { WifiBars(null); Spacer(Modifier.width(5.dp)); Text("No signal", color = C.muted, fontSize = 13.sp) }
                else device?.wifiRssi?.takeIf { it > -100 }?.let { r -> Row(verticalAlignment = Alignment.CenterVertically) { WifiBars(r); Spacer(Modifier.width(5.dp)); Text("$r dBm", color = C.muted, fontSize = 13.sp) } }
                if (f.wired) Row(verticalAlignment = Alignment.CenterVertically) { Icon(Ic.plug, null, tint = C.muted, modifier = Modifier.size(15.dp)); Spacer(Modifier.width(4.dp)); Text("Wired power", color = C.muted, fontSize = 13.sp) }
                else device?.battery?.let { Battery(it) }
                f.firmware?.let { Text("Firmware $it", color = C.muted, fontSize = 13.sp) }
            }
        }
        }
    }
}

@Composable
private fun ActionChip(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, primary: Boolean = false, onClick: () -> Unit) {
    val fg = if (primary) Color(0xFF111111) else Color.White
    Row(
        Modifier.height(32.dp).clip(RoundedCornerShape(50)).background(if (primary) Color.White else Color(0x40FFFFFF)).clickable(onClick = onClick).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = fg, modifier = Modifier.size(15.dp))
        Spacer(Modifier.width(5.dp))
        Text(label, color = fg, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}

// ---- rename -------------------------------------------------------------------------------------------

@Composable
private fun RenameDialog(model: AppModel, sn: String, current: String, onDone: () -> Unit) {
    var text by rememberSaveable { mutableStateOf(current) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    val clean = text.trim()
    val ok = clean.isNotEmpty() && clean != current && clean.toByteArray(Charsets.UTF_8).size <= 127
    fun save() {
        if (!ok || busy) return
        busy = true
        error = null
        model.renameDevice(sn, clean) { err ->
            busy = false
            if (err == null) onDone() else error = "Couldn't rename it: ${err.message ?: err}"
        }
    }
    AlertDialog(
        onDismissRequest = { if (!busy) onDone() },
        containerColor = C.panel,
        title = { Text("Rename camera", color = C.text) },
        text = {
            Column {
                OutlinedTextField(
                    text, { text = it.take(64); error = null }, singleLine = true, enabled = !busy,
                    label = { Text("Name") },
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { save() }),
                    colors = OutlinedTextFieldDefaults.colors(focusedTextColor = C.text, unfocusedTextColor = C.text, focusedBorderColor = C.accent, cursorColor = C.accent, focusedLabelColor = C.accent),
                    modifier = Modifier.fillMaxWidth().focusRequester(focus),
                )
                Text(
                    error ?: "The HomeBase passes the new name on to the eufy app too.",
                    color = if (error != null) C.bad else C.muted, fontSize = 12.5.sp, modifier = Modifier.padding(top = 8.dp),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { save() }, enabled = ok && !busy) {
                if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = C.accent) else Text("Save", color = if (ok) C.accent else C.muted)
            }
        },
        dismissButton = { TextButton(onClick = onDone, enabled = !busy) { Text("Cancel", color = C.muted) } },
    )
}

// ---- all info -------------------------------------------------------------------------------------------

@Composable
private fun CamAllInfo(f: CamFacts) {
    var open by rememberSaveable { mutableStateOf(false) }
    val count = f.rawParams.size + f.rawRecord.size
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
            if (f.rawParams.isNotEmpty()) { SubHead("Cloud params"); Rows(f.rawParams, mono = true) }
            if (f.rawRecord.isNotEmpty()) { SubHead("Device record"); Rows(f.rawRecord, mono = true) }
            Text(
                "Passwords, keys, P2P ids and account details are never shown.",
                color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
            )
        }
    }
}

// ---- what the record, params and readings say ------------------------------------------------------------

private val WIRED = setOf("T8172", "T8600")

/** The camera's facts sorted into the page's cards; whatever no card uses goes to "All info". */
internal class CamFacts(
    val model: String?,
    val modelName: String?,
    val firmware: String?,
    val wired: Boolean,
    val status: List<Fact>,
    val network: List<Fact>,
    val readings: List<Fact>,
    val hardware: List<Fact>,
    val rawParams: List<Fact>,
    val rawRecord: List<Fact>,
) {
    companion object {
        fun of(sn: String, device: Device?, d: StationDetails?): CamFacts {
            val usedP = HashSet<Int>()
            val usedR = HashSet<String>()
            val params = d?.params?.associateBy { it.id } ?: emptyMap()
            fun p(id: Int): String? = params[id]?.value?.takeIf { it.isNotBlank() }?.also { usedP += id }
            fun r(vararg keys: String): String? = keys.firstNotNullOfOrNull { k -> d?.record?.get(k)?.takeIf { it.isNotBlank() }?.also { usedR += k } }
            fun MutableList<Fact>.add(label: String, value: String?, color: Color? = null) { if (value != null) add(Fact(label, value, color)) }

            r("device_name", "device_sn")
            val model = r("device_model") ?: device?.model?.takeIf { it.isNotEmpty() }
            val firmware = r("main_sw_version")
            val wired = model?.uppercase()?.take(5) in WIRED

            val status = mutableListOf<Fact>()
            status.add("State", when (device?.state) { CameraState.ON -> "On"; CameraState.OFF -> "Switched off"; CameraState.OFFLINE -> "Offline (not connected to the HomeBase)"; null -> null })
            status.add("Power", if (wired) "Wired" else device?.battery?.let { "Battery, $it%" })
            status.add("Signal", device?.wifiRssi?.takeIf { it > -100 }?.let { r -> "$r dBm (" + when { r >= -50 -> "excellent"; r >= -60 -> "good"; r >= -70 -> "fair"; else -> "weak" } + ")" })
            status.add("Firmware update", updateText(r("needUpdate", "need_update"), p(1134)))
            status.add("Added to the account", r("create_time")?.takeIf { (it.toLongOrNull() ?: 1) > 0 }?.let { date(it) })
            status.add("Cloud record updated", r("update_time")?.takeIf { (it.toLongOrNull() ?: 1) > 0 }?.let { date(it) })

            val network = mutableListOf<Fact>()
            network.add("IP address", d?.lanIp ?: r("ip_addr", "local_ip"))
            network.add("Wi-Fi network", r("wifi_ssid"))
            network.add("Wi-Fi MAC", r("wifi_mac"))
            network.add("Bluetooth MAC", r("bt_mac"))

            // The readable properties the backend knows by name (battery, nightVision, motionDetection, …).
            val shown = setOf("battery", "wifiRssi", "enabled")
            val readings = device?.props.orEmpty().filterKeys { it !in shown && device?.props?.get(it) != null }.toSortedMap().map { (k, v) -> Fact(propLabel(k), propText(v)) }

            val hardware = mutableListOf<Fact>()
            hardware.add("Model", modelLabel(model))
            hardware.add("Serial number", d?.sn ?: sn)
            hardware.add("Firmware", firmware)
            hardware.add("Firmware released", r("main_sw_time")?.let { date(it) })
            hardware.add("Secondary firmware", r("sec_sw_version"))
            hardware.add("Secondary firmware released", r("sec_sw_time")?.let { date(it) })
            hardware.add("Hardware version", r("main_hw_version"))
            hardware.add("Secondary hardware", r("sec_hw_version"))
            hardware.add("Device type", r("device_type"))
            hardware.add("SKU", r("sku_number"))
            hardware.add("Lot", r("lot_number"))
            hardware.add("Cloud device id", r("device_id"))
            hardware.add("HomeBase", r("station_sn"))

            val rawParams = d?.params.orEmpty().filter { it.id !in usedP }.map { sp ->
                Fact(listOfNotNull(sp.name, "#${sp.id}").joinToString(" "), sp.value + (sp.updatedSec?.let { "  (${date(it.toString())})" } ?: ""))
            }
            val rawRecord = d?.record.orEmpty().filterKeys { it !in usedR }.map { (k, v) -> Fact(k, if (k.endsWith("_time") && v.all { it.isDigit() }) "$v (${date(v)})" else v) }
            return CamFacts(model, modelName(model), firmware, wired, status, network, readings, hardware, rawParams, rawRecord)
        }

        /** "nightVision" → "Night vision". */
        private fun propLabel(k: String): String =
            k.replace(Regex("([a-z])([A-Z])"), "$1 $2").lowercase().replaceFirstChar { it.uppercase() }

        private fun propText(v: Any?): String = when (v) {
            true -> "On"
            false -> "Off"
            is Double -> if (v % 1.0 == 0.0) v.toLong().toString() else v.toString()
            else -> v.toString()
        }
    }
}
