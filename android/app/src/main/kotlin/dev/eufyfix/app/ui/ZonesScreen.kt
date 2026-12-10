package dev.eufyfix.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.ActivityZones
import dev.eufyfix.core.api.Zone
import dev.eufyfix.core.api.ZoneLens
import dev.eufyfix.core.api.ZoneList
import dev.eufyfix.core.api.ZonePoint
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.math.sin

/*
 * A camera's activity zones (research/activity-zones.md): drawn over the latest event picture (the S4's wide lens:
 * the top half of its stacked picture) or, for a PTZ preset position, that preset's picture, so nothing streams and
 * the PTZ doesn't move. Zones are fractions of the lens's picture; edits stay a draft per list until Save, which
 * writes that one list and waits for the HomeBase to confirm it.
 */

/** The editor's state for one camera: what the camera holds, the drafts, the pictures. */
@Stable
private class ZonesState(val model: AppModel, val sn: String) {
    var data by mutableStateOf<ActivityZones?>(null)
    var loading by mutableStateOf(true)
    var error by mutableStateOf<String?>(null)
    /** The list on screen: lens, and the PTZ lens's preset position. */
    var lens by mutableStateOf(ZoneLens.WIDE)
    var position by mutableStateOf<Int?>(null)
    /** list key → unsaved zones. */
    val drafts = mutableStateMapOf<String, List<Zone>>()
    var selected by mutableStateOf<Int?>(null)
    var saving by mutableStateOf(false)
    var status by mutableStateOf<String?>(null)
    var statusBad by mutableStateOf(false)
    /** The enabled PTZ presets (null until read). */
    var presets by mutableStateOf<List<Int>?>(null)
    var presetsFailed by mutableStateOf(false)
    var widePicture by mutableStateOf<ImageBitmap?>(null)
    var widePictureDone by mutableStateOf(false)
    val presetPictures = mutableStateMapOf<Int, ImageBitmap?>()

    val key: String get() = ZoneList(lens, if (lens == ZoneLens.PTZ) position else null, emptyList()).key

    fun stored(): List<Zone> = data?.list(lens, if (lens == ZoneLens.PTZ) position else null)?.zones.orEmpty()
    fun zones(): List<Zone> = drafts[key] ?: stored()
    fun changed(k: String = key): Boolean {
        val d = drafts[k] ?: return false
        val (l, p) = k.split(":").let { it[0].toInt() to it.getOrNull(1)?.toInt() }
        return deviceForm(d) != deviceForm(data?.list(l, p)?.zones.orEmpty())
    }

    /** Zones as the camera's 0–1000 points (the core's rounding): a zone dragged away and back is unchanged. */
    private fun deviceForm(zones: List<Zone>) = zones.map { z -> z.points.map { (it.x * 1000).roundToInt().coerceIn(0, 1000) to (it.y * 1000).roundToInt().coerceIn(0, 1000) } }

    fun edit(zones: List<Zone>) {
        drafts[key] = zones
        status = null
    }

    /** The PTZ lens's positions: the presets in use, and any position that holds zones without one. */
    fun positions(): List<Int> = ((presets ?: emptyList()) + data?.lists.orEmpty().filter { it.lens == ZoneLens.PTZ && it.zones.isNotEmpty() }.mapNotNull { it.position }).distinct().sorted()

    suspend fun load() {
        loading = true
        try {
            // Fresh from the HomeBase: another app may have changed them since the table was last read.
            data = model.backend.activityZones(sn, fresh = true)
            error = if (data == null) "This camera has no activity zones." else null
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            error = e.message ?: e.toString()
        } finally {
            loading = false
        }
    }

    suspend fun loadWidePicture() {
        // The card's picture shows at once (already the wide lens); the latest event picture replaces it.
        model.home.value.pictures[sn]?.takeIf { !it.live }?.let { widePicture = it.image }
        try {
            model.backend.latestPicture(sn)?.jpeg?.let { jpeg ->
                withContext(Dispatchers.Default) { AppModel.decodeCard(jpeg) }?.let { widePicture = it.asImageBitmap() }
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (_: Exception) {
        } finally {
            widePictureDone = true
        }
    }

    suspend fun loadPresets() {
        presetsFailed = false
        presets = try {
            model.backend.ptzPresets(sn).filter { it.enabled }.map { it.id }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (_: Exception) {
            presetsFailed = true
            emptyList()
        }
        if (position == null) position = positions().firstOrNull()
        for (i in positions()) {
            if (i in presetPictures) continue
            presetPictures[i] = try {
                // Stacked like the event pictures: the PTZ lens is the bottom half.
                model.backend.presetPicture(sn, i)?.jpeg?.let { j -> withContext(Dispatchers.Default) { AppModel.decodeCard(j, ptzLens = true) }?.asImageBitmap() }
            } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { null }
        }
    }

    fun save() {
        if (saving || !changed()) return
        val list = ZoneList(lens, if (lens == ZoneLens.PTZ) position else null, zones())
        saving = true
        status = "Saving…"
        statusBad = false
        model.viewModelScope.launch {
            try {
                model.backend.setActivityZones(sn, list)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                status = "Not saved: ${e.message ?: e}"
                statusBad = true
                saving = false
                return@launch
            }
            // Saved: show the zones as the HomeBase now holds them, or as sent if that read fails.
            val now = try { model.backend.activityZones(sn) } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { null }
            data = now ?: data?.let { d -> d.copy(lists = d.lists.filterNot { it.key == list.key } + list) }
            drafts -= list.key
            status = "Saved"
            saving = false
        }
    }
}

@Composable
fun ZonesScreen(model: AppModel, sn: String, onClose: () -> Unit) {
    BackHandler(onBack = onClose)
    val st = remember(sn) { ZonesState(model, sn) }
    val home by model.home.collectAsStateWithLifecycle()
    val name = home.cameras.firstOrNull { it.sn == sn }?.name ?: "Camera"
    LaunchedEffect(sn) { st.load() }
    LaunchedEffect(sn) { st.loadWidePicture() }
    val d = st.data
    LaunchedEffect(d?.perPosition) { if (d?.perPosition == true && st.presets == null) st.loadPresets() }

    Column(Modifier.fillMaxSize().background(C.bg).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onClose) { Icon(Ic.back, "Back", tint = C.text, modifier = Modifier.size(22.dp)) }
            Column(Modifier.weight(1f)) {
                Text("Activity zones", fontWeight = FontWeight.SemiBold, fontSize = 18.sp, color = C.text)
                Text(name, color = C.muted, fontSize = 12.5.sp)
            }
        }
        Column(
            Modifier.fillMaxSize().verticalScroll(rememberScrollState())
                .wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 720.dp)
                .padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 16.dp)
                .insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)),
        ) {
            when {
                d == null && st.loading -> Row(Modifier.padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = C.accent)
                    Spacer(Modifier.width(10.dp))
                    Text("Reading the zones from the HomeBase…", color = C.muted, fontSize = 13.sp)
                }
                d == null -> Text("Couldn't read the zones: ${st.error}", color = C.bad, fontSize = 13.sp, modifier = Modifier.padding(14.dp))
                else -> Editor(st, d)
            }
        }
    }
}

@Composable
private fun Editor(st: ZonesState, d: ActivityZones) {
    if (d.perPosition) {
        Row(Modifier.padding(bottom = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            LensTab("Wide lens", st.lens == ZoneLens.WIDE, dot = st.changed("${ZoneLens.WIDE}")) { if (!st.saving) { st.lens = ZoneLens.WIDE; st.selected = null } }
            LensTab("PTZ lens", st.lens == ZoneLens.PTZ, dot = st.drafts.keys.any { it.startsWith("${ZoneLens.PTZ}:") && st.changed(it) }) { if (!st.saving) { st.lens = ZoneLens.PTZ; st.selected = null } }
        }
    }
    val ptz = st.lens == ZoneLens.PTZ
    if (ptz) {
        val positions = st.positions()
        val scope = rememberCoroutineScope()
        if (st.presets == null) Text("Reading the presets…", color = C.muted, fontSize = 13.sp, modifier = Modifier.padding(bottom = 10.dp))
        else if (positions.isEmpty() && st.presetsFailed) Text(
            "Couldn't read the presets. Tap to try again.", color = C.bad, fontSize = 13.sp,
            modifier = Modifier.padding(bottom = 10.dp).clickable(onClickLabel = "Read the presets again") { st.presets = null; scope.launch { st.loadPresets() } },
        )
        else if (positions.isEmpty()) Text("Save a preset position first: the PTZ lens's zones belong to one.", color = C.muted, fontSize = 13.sp, modifier = Modifier.padding(bottom = 10.dp))
        else Row(Modifier.horizontalScroll(rememberScrollState()).padding(bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (p in positions) PositionTile(st, p)
        }
        if (positions.isNotEmpty()) Text("Each preset position has its own zones.", color = C.muted, fontSize = 12.5.sp, modifier = Modifier.padding(bottom = 10.dp))
    }
    if (ptz && st.position == null) return

    val picture = if (ptz) st.presetPictures[st.position] else st.widePicture
    val pictureLoading = if (ptz) st.position !in st.presetPictures else !st.widePictureDone
    ZoneCanvas(st, d, picture, pictureLoading)

    val zones = st.zones()
    Text(
        if (zones.isEmpty()) "No zones: the whole picture is watched." else "Only motion inside the zones starts a recording.",
        color = C.muted, fontSize = 13.sp, modifier = Modifier.padding(top = 10.dp, start = 4.dp),
    )
    val full = zones.size >= d.maxZones
    Row(Modifier.fillMaxWidth().padding(top = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        ZoneButton(Ic.plus, "Add zone", enabled = !full && !st.saving) {
            val aspect = picture?.let { it.width.toFloat() / it.height } ?: (16f / 9f)
            val sides = zones.firstOrNull()?.points?.size ?: d.sides
            st.edit(zones + newZone(sides, aspect))
            st.selected = zones.size
        }
        ZoneButton(IcX.trash, "Delete zone", enabled = st.selected != null && !st.saving) {
            st.selected?.let { i -> st.edit(zones.filterIndexed { k, _ -> k != i }) }
            st.selected = null
        }
    }
    if (full) Text("At most ${d.maxZones} zones.", color = C.muted, fontSize = 12.5.sp, modifier = Modifier.padding(top = 6.dp, start = 4.dp))
    Row(Modifier.fillMaxWidth().padding(top = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        ZoneButton(Ic.replay, "Undo changes", enabled = st.changed() && !st.saving) { st.drafts -= st.key; st.selected = null; st.status = null }
        ZoneButton(Ic.save, "Save", enabled = st.changed() && !st.saving, primary = true) { st.save() }
        if (st.saving) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = C.accent)
    }
    st.status?.let { Text(it, color = if (st.statusBad) C.bad else C.muted, fontSize = 13.sp, modifier = Modifier.padding(top = 10.dp, start = 4.dp)) }
    Text(
        (if (d.fromStation) "Zones from the HomeBase." else "Zones from eufy's cloud copy (the HomeBase's own table hasn't arrived).") +
            " Saving sends them to the camera through the HomeBase and keeps them in eufy's cloud too.",
        color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(top = 14.dp, start = 4.dp),
    )
}

/** A regular-looking polygon in the middle of a picture [aspect] wide per unit high (eufy's editor starts with a hexagon). */
private fun newZone(sides: Int, aspect: Float): Zone {
    val rx = 0.15
    val ry = (0.15 * aspect).coerceAtMost(0.4)
    return Zone((0 until sides).map { k ->
        val a = 2 * Math.PI * k / sides + if (sides == 4) Math.PI / 4 else 0.0
        ZonePoint((0.5 + rx * cos(a)).coerceIn(0.0, 1.0), (0.5 + ry * sin(a)).coerceIn(0.0, 1.0))
    })
}

/**
 * The picture with the zones over it. Tap a zone to pick it; drag a corner of the picked zone to move that corner, or
 * inside it to move the whole zone (kept inside the picture).
 */
@Composable
private fun ZoneCanvas(st: ZonesState, d: ActivityZones, picture: ImageBitmap?, loading: Boolean) {
    val aspect = picture?.let { it.width.toFloat() / it.height } ?: (16f / 9f)
    val shape = RoundedCornerShape(14.dp)
    val zonesNow by rememberUpdatedState(st.zones())
    Box(Modifier.fillMaxWidth().aspectRatio(aspect).clip(shape).background(Color(0xFF0A0B0E)).border(1.dp, C.line, shape)) {
        if (picture != null) Image(picture, null, contentScale = ContentScale.FillBounds, modifier = Modifier.fillMaxSize())
        else Text(if (loading) "Loading the picture…" else "No picture yet", color = C.muted, fontSize = 13.sp, modifier = Modifier.align(Alignment.Center))
        val handle = with(androidx.compose.ui.platform.LocalDensity.current) { 22.dp.toPx() }
        Canvas(
            Modifier.fillMaxSize()
                .pointerInput(st.key, d) {
                    detectTapGestures { o ->
                        if (st.saving) return@detectTapGestures
                        val z = zonesNow
                        st.selected = z.indices.lastOrNull { inside(z[it], o, size.width.toFloat(), size.height.toFloat()) }
                    }
                }
                .pointerInput(st.key, d) {
                    // What a drag moves: a corner (zone, point) or a whole zone (zone, -1).
                    var target: Pair<Int, Int>? = null
                    detectDragGestures(
                        onDragStart = { o ->
                            // Nothing moves while a save is under way: the edit would be dropped when it lands.
                            if (st.saving) { target = null; return@detectDragGestures }
                            val w = size.width.toFloat()
                            val h = size.height.toFloat()
                            val z = zonesNow
                            val sel = st.selected
                            val corner = sel?.takeIf { it in z.indices }?.let { i -> z[i].points.indices.minByOrNull { k -> dist(z[i].points[k], o, w, h) }?.takeIf { k -> dist(z[i].points[k], o, w, h) <= handle * 1.4f }?.let { i to it } }
                            target = corner ?: z.indices.lastOrNull { inside(z[it], o, w, h) }?.let { i -> st.selected = i; i to -1 }
                        },
                        onDragEnd = { target = null },
                        onDragCancel = { target = null },
                        onDrag = { change, delta ->
                            val (i, k) = target ?: return@detectDragGestures
                            change.consume()
                            val z = zonesNow
                            if (i !in z.indices) return@detectDragGestures
                            val dx = delta.x / size.width
                            val dy = delta.y / size.height
                            val moved = if (k >= 0) {
                                Zone(z[i].points.mapIndexed { n, p -> if (n == k) ZonePoint((p.x + dx).coerceIn(0.0, 1.0), (p.y + dy).coerceIn(0.0, 1.0)) else p })
                            } else {
                                // The whole zone, no further than the picture's edge.
                                val ddx = dx.toDouble().coerceIn(-z[i].points.minOf { it.x }, 1 - z[i].points.maxOf { it.x })
                                val ddy = dy.toDouble().coerceIn(-z[i].points.minOf { it.y }, 1 - z[i].points.maxOf { it.y })
                                Zone(z[i].points.map { ZonePoint(it.x + ddx, it.y + ddy) })
                            }
                            st.edit(z.mapIndexed { n, zz -> if (n == i) moved else zz })
                        },
                    )
                },
        ) {
            val zones = st.zones()
            zones.forEachIndexed { i, z ->
                val sel = i == st.selected
                val path = Path().apply {
                    z.points.forEachIndexed { k, p -> val o = Offset((p.x * size.width).toFloat(), (p.y * size.height).toFloat()); if (k == 0) moveTo(o.x, o.y) else lineTo(o.x, o.y) }
                    close()
                }
                drawPath(path, C.accent.copy(alpha = if (sel) 0.35f else 0.22f))
                drawPath(path, if (sel) Color.White else C.accent, style = Stroke(width = 2.dp.toPx()))
                if (sel) for (p in z.points) {
                    val o = Offset((p.x * size.width).toFloat(), (p.y * size.height).toFloat())
                    drawCircle(Color.White, radius = 7.dp.toPx(), center = o)
                    drawCircle(C.accent, radius = 4.5.dp.toPx(), center = o)
                }
            }
        }
    }
}

private fun dist(p: ZonePoint, o: Offset, w: Float, h: Float): Float = hypot(p.x.toFloat() * w - o.x, p.y.toFloat() * h - o.y)

/** Whether [o] (pixels) is inside [z] on a [w]×[h] picture (even-odd rule). */
private fun inside(z: Zone, o: Offset, w: Float, h: Float): Boolean {
    val x = o.x / w
    val y = o.y / h
    var c = false
    val p = z.points
    var j = p.lastIndex
    for (i in p.indices) {
        if ((p[i].y > y) != (p[j].y > y) && x < (p[j].x - p[i].x) * (y - p[i].y) / (p[j].y - p[i].y) + p[i].x) c = !c
        j = i
    }
    return c
}

@Composable
private fun LensTab(label: String, on: Boolean, dot: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(50)
    Row(
        Modifier.height(34.dp).clip(shape).background(if (on) C.accent else C.panel2).border(1.dp, if (on) C.accent else C.line, shape).clickable(onClick = onClick).padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = if (on) Color.White else C.text, fontSize = 13.5.sp, fontWeight = FontWeight.Medium)
        if (dot) { Spacer(Modifier.width(6.dp)); Box(Modifier.size(6.dp).clip(CircleShape).background(if (on) Color.White else C.warn)) }
    }
}

@Composable
private fun PositionTile(st: ZonesState, p: Int) {
    val on = st.position == p
    val shape = RoundedCornerShape(10.dp)
    val pic = st.presetPictures[p]
    Column(Modifier.width(112.dp).clickable { if (!st.saving) { st.position = p; st.selected = null } }) {
        Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f).clip(shape).background(Color(0xFF0A0B0E)).border(if (on) 2.dp else 1.dp, if (on) C.accent else C.line, shape)) {
            if (pic != null) Image(pic, positionName(st, p), contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
            else if (p !in st.presetPictures) CircularProgressIndicator(Modifier.size(16.dp).align(Alignment.Center), strokeWidth = 2.dp, color = C.accent)
        }
        Row(Modifier.padding(top = 4.dp, start = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(positionName(st, p), color = if (on) C.accent else C.text, fontSize = 12.5.sp, fontWeight = FontWeight.Medium)
            if (st.changed("${ZoneLens.PTZ}:$p")) { Spacer(Modifier.width(5.dp)); Box(Modifier.size(6.dp).clip(CircleShape).background(C.warn)) }
        }
    }
}

/** "Preset N" for a saved preset; a position that holds zones without one is "Position N". */
private fun positionName(st: ZonesState, p: Int) = if (st.presets?.contains(p) == true) "Preset ${p + 1}" else "Position ${p + 1}"

@Composable
private fun ZoneButton(icon: ImageVector, label: String, enabled: Boolean, primary: Boolean = false, onClick: () -> Unit) {
    val shape = RoundedCornerShape(50)
    val bg = when { !enabled -> C.panel; primary -> C.accent; else -> C.panel2 }
    val fg = when { !enabled -> C.muted.copy(alpha = 0.6f); primary -> Color.White; else -> C.text }
    Row(
        Modifier.height(38.dp).clip(shape).background(bg).border(1.dp, if (primary && enabled) C.accent else C.line, shape)
            .let { if (enabled) it.clickable(onClick = onClick) else it }.padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = fg, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(6.dp))
        Text(label, color = fg, fontSize = 13.5.sp, fontWeight = FontWeight.Medium)
    }
}

/** The camera page's summary of a camera's zones: "Whole picture", "1 zone", and for the S4 its PTZ positions. */
internal fun zonesSummary(z: ActivityZones): String {
    val wide = z.list(ZoneLens.WIDE, null).zones.size
    val base = if (wide == 0) "Whole picture" else if (wide == 1) "1 zone" else "$wide zones"
    val positions = z.lists.count { it.lens == ZoneLens.PTZ && it.zones.isNotEmpty() }
    return if (positions == 0) base else "$base · PTZ: $positions position${if (positions == 1) "" else "s"}"
}
