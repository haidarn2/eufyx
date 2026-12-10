package dev.eufyfix.core.tools

import dev.eufyfix.core.direct.EufyCloud
import dev.eufyfix.core.direct.FileSessionStore
import dev.eufyfix.core.direct.MemorySessionStore
import dev.eufyfix.core.direct.DirectBackend
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.io.File

/** Desktop probe for exercising the protocol against the real HomeBase. */
fun main(args: Array<String>) {
    println("eufyx core probe: ${args.joinToString(" ")}")
    // The web server's session: EUFY_SESSION, else .eufy-session.json in the nearest folder up that has one.
    val sessionFile = File(System.getenv("EUFY_SESSION")
        ?: generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, ".eufy-session.json") }.firstOrNull { it.exists() }?.path
        ?: ".eufy-session.json")
    // Read-only: resumed into memory, never written back to the Node server's file.
    val store = FileSessionStore(sessionFile, readOnly = true)
    val cloud = EufyCloud(store, log = { System.err.println(it) })
    when (args.firstOrNull()) {
        "raw" -> runBlocking {
            val recs = cloud.deviceRecords()
            val out = File(args.getOrElse(1) { "raw-devices.json" })
            out.writeText(JsonArray(recs.map { maskSecrets(it) }).toString())
            println("${recs.size} records -> $out")
        }
        "devices" -> runBlocking {
            val t0 = System.currentTimeMillis()
            val list = dev.eufyfix.core.direct.DeviceMapper.load(cloud)
            println("${list.size} devices in ${System.currentTimeMillis() - t0} ms")
            for (i in list) {
                val d = i.device
                println("${d.sn} ${d.name} ${d.model} ${d.kind} station=${d.stationSn} ch=${d.channel} state=${d.state} battery=${d.battery} rssi=${d.wifiRssi} nightVision=${d.props["nightVision"]} enabled=${d.props["enabled"]} ptz=${d.hasPtz} did=${if (i.p2pDid != null) "yes" else "no"} admin=${if (i.adminUserId != null) "yes" else "no"} lan=${dev.eufyfix.core.direct.DeviceMapper.freshestLanIp(i.raw)}")
            }
            args.getOrNull(1)?.let { f ->
                File(f).writeText(JsonArray(list.map { i ->
                    dev.eufyfix.core.direct.toJson(mapOf("sn" to i.sn, "capabilities" to i.device.capabilities.toList(), "properties" to i.device.props))
                }).toString())
            }
        }
        "connect" -> runBlocking {
            val list = dev.eufyfix.core.direct.DeviceMapper.load(cloud, overlay = false)
            val hb = list.first { it.device.kind == dev.eufyfix.core.api.DeviceKind.HOMEBASE }
            val stations = dev.eufyfix.core.direct.Stations(cloud, { System.err.println(it) })
            val addr = dev.eufyfix.core.direct.Stations.StationAddr(hb.sn, hb.p2pDid!!, dev.eufyfix.core.direct.DeviceMapper.freshestLanIp(hb.raw), hb.adminUserId!!)
            val t0 = System.currentTimeMillis()
            val s = stations.controlSession(addr)
            println("connected + level-2=${s.hasLevel2Key} in ${System.currentTimeMillis() - t0} ms (cipher ${s.gatewayCipherId})")
            val counts = java.util.concurrent.ConcurrentHashMap<String, Int>()
            s.frameListeners += { f -> counts.merge("${f.commandId}/ch${f.channel}/dt${f.dataType}", 1, Int::plus); if (f.json != null && counts.size < 40) println("  frame ${f.commandId} ch${f.channel}: ${f.json.toString().take(160)}") }
            val secs = args.getOrNull(1)?.toInt() ?: 10
            kotlinx.coroutines.delay(secs * 1000L)
            println("frames: $counts alive=${s.pathAnswering}")
            stations.closeAll()
        }
        "live" -> {
            val sn = args[1]
            val secs = args.getOrNull(2)?.toInt() ?: 10
            val out = args.getOrNull(3)
            DirectBackend(store, log = { System.err.println(it) }).use { b ->
                runBlocking { b.devices() }
                val repeat = args.getOrNull(4)?.toInt() ?: 1
                for (i in 1..repeat) {
                    val sink = CaptureSink(if (i == 1) out else null)
                    val t0 = System.currentTimeMillis()
                    sink.t0 = t0
                    // EUFY_LENS=both|wide|ptz|pip|pipptz (dual-lens cameras; default both)
                    val h = b.live(sn, sink, audio = true, lens = dev.eufyfix.core.api.Lens.of(System.getenv("EUFY_LENS")))
                    Thread.sleep(secs * 1000L)
                    h.close()
                    Thread.sleep(800)
                    sink.report("live #$i", System.currentTimeMillis() - t0)
                }
            }
        }
        "research" -> Research.run(args.drop(1), store)
        "auth" -> runBlocking {
            println("resume: ${dev.eufyfix.core.direct.DirectAuth(store).resume()}")
        }
        "event" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking { b.devices() }
            val sink = CaptureSink(args.getOrNull(3))
            val t0 = System.currentTimeMillis(); sink.t0 = t0
            val h = b.eventPlayback(args[1], args[2], sink)
            sink.done.await(120, java.util.concurrent.TimeUnit.SECONDS)
            h.close()
            sink.report("event", System.currentTimeMillis() - t0)
        }
        "presets" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking { println(dev.eufyfix.core.direct.Control.presets(b, args[1]).joinToString(System.lineSeparator()) { it.toString().take(200) }) }
        }
        // zoneresend <camera sn> [lens] [position]: a WRITE (the user's OK first): one list of activity zones sent back
        // exactly as the HomeBase holds it (refused unless the planned write matches the table point for point), to
        // check the frame and the answer; then the table is read again and the cloud upload given time to finish.
        "zoneresend" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                b.devices()
                val sn = args[1]
                val lens = args.getOrNull(2)?.toInt() ?: 0
                val pos = args.getOrNull(3)?.toInt()
                val z = b.activityZones(sn, fresh = true) ?: error("no zones offered")
                check(z.fromStation) { "the station's table didn't arrive" }
                val list = z.list(lens, pos)
                val i = b.info(sn)
                val held = b.stations.tables[i.stationSn]?.of(i.channel!!).orEmpty()
                val plan = dev.eufyfix.core.direct.ZoneSpecs.plan(dev.eufyfix.core.direct.DeviceSpecs.Ctx(i.model, i.channel!!, 0, held, i.adminUserId), list)
                check(list.zones.isNotEmpty() && plan.check!!(held)) { "the write wouldn't be the held value unchanged: not sent" }
                println("sending ${list.key} unchanged: ${list.zones.size} zone(s)")
                val t = System.currentTimeMillis()
                val r = runCatching { b.setActivityZones(sn, list) }
                println("write: ${r.exceptionOrNull()?.message ?: "confirmed"} in ${System.currentTimeMillis() - t} ms")
                kotlinx.coroutines.delay(8_000) // the cloud upload runs in the background
                val after = b.activityZones(sn, fresh = true)
                println("table again: ${if (after?.list(lens, pos) == list) "the same zones" else "DIFFERENT: ${after?.list(lens, pos)}"}")
            }
        }
        // zones <camera sn…>: each camera's activity zones as the backend reads them (read-only).
        "zones" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                b.devices()
                for (sn in args.drop(1)) {
                    val z = b.activityZones(sn)
                    println("${sn.take(7)}…: ${if (z == null) "no zones offered" else "max ${z.maxZones}, perPosition ${z.perPosition}, fromStation ${z.fromStation}"}")
                    z?.lists?.forEach { l -> println("  ${l.key}: ${l.zones.joinToString("  ") { zone -> zone.points.joinToString(" ") { "(%.3f,%.3f)".format(it.x, it.y) } }.ifEmpty { "none (the whole picture)" }}") }
                }
            }
        }
        // fav <camera sn> <record id> <1|0> <variant>: a favourite WRITE sent one way (research; the user's OK first),
        // printing every answer for 8 s, then the row's has_lock as the HomeBase lists it. Variants: db (CMD_DATABASE
        // path, level 1, mChannel 255), l2 (1350 sealed, mChannel 255), l2ch (1350 sealed, the camera's channel),
        // dbch (level 1, the camera's channel); a "-nt" suffix leaves the transaction out.
        "fav" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                val (sn, id, on, variant) = listOf(args[1], args[2], args[3], args[4])
                val rid = id.toLong()
                val fav = on == "1"
                val asText = variant.endsWith("-s")
                val noTx = variant.removeSuffix("-s").endsWith("-nt")
                val v = variant.removeSuffix("-s").removeSuffix("-nt")
                val s = b.controlSession(sn)
                val ch = if (v.endsWith("ch")) b.cameraChannel(sn) else 255
                val inner = dev.eufyfix.core.direct.EventEdits.favoriteInner(rid, fav, System.currentTimeMillis().toString()).let { if (noTx) it - "transaction" else it }
                    .let { m -> if (asText) m + ("payload" to listOf(linkedMapOf("data" to listOf(linkedMapOf("field" to "has_lock", "val" to if (fav) "1" else "0")), "id" to id))) else m }
                val l: (dev.eufyfix.core.direct.P2PFrame) -> Unit = { f -> println("  <- ${f.commandId} ch${f.channel} ${f.data.size} B: ${f.json?.toString()?.take(300) ?: ("not json, sign " + f.signCode + " type " + f.dataType + ": " + f.data.take(48).joinToString("") { "%02x".format(it) })}") }
                s.frameListeners += l
                println("sending $v${if (noTx) " (no transaction)" else ""} ch$ch: $inner")
                when (v) {
                    "db", "dbch" -> s.sendDatabase(dev.eufyfix.core.direct.jsonString(linkedMapOf("account_id" to s.adminUserId, "cmd" to 1306, "mChannel" to ch, "mValue3" to 0, "payload" to inner)), ch)
                    else -> println("sent: ${s.sendSetPayloadSealed(1306, ch, inner, mValue3 = 0)}")
                }
                kotlinx.coroutines.delay(8_000)
                s.frameListeners -= l
                val row = b.db.recordRow(sn, id)
                println("has_lock now: ${(row as? kotlinx.serialization.json.JsonObject)?.get("has_lock")}")
            }
        }
        // row <camera sn> <record id>: the event's row as the HomeBase lists it (read-only).
        "row" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking { println(b.db.recordRow(args[1], args[2])) }
        }
        // presetpic <camera sn> [slot…]: each saved preset's picture (1700 / 6097, read-only): its size and how long it took.
        "presetpic" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                for (i in args.drop(2).map { it.toInt() }.ifEmpty { listOf(0, 1, 2, 3) }) {
                    val t0 = System.currentTimeMillis()
                    val r = runCatching { b.presetPicture(args[1], i) }
                    println("preset ${i}: ${r.fold({ "${it?.jpeg?.size ?: 0} bytes" }, { "failed: $it" })} in ${System.currentTimeMillis() - t0} ms")
                }
            }
        }
        "events" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                val t0 = System.currentTimeMillis()
                val ev = b.events(args[1], args[2])
                println("${ev.size} events in ${System.currentTimeMillis() - t0} ms")
                for (e in ev) println("  ${e.id} ${e.start} → ${e.end.takeLast(8)} ${e.startSec}-${e.endSec} ${e.types}${if (e.favorite) " favourite" else ""}")
                args.getOrNull(3)?.let { f -> File(f).writeText(dev.eufyfix.core.direct.toJson(ev.map { mapOf("id" to it.id, "start" to it.start, "end" to it.end, "startSec" to it.startSec, "endSec" to it.endSec, "types" to it.types) }).toString()) }
            }
        }
        // watch <camera sn> [minutes] [play]: re-read today's station rows every 2 s and print each new or changed row
        // (when it appeared against its start time, end time, frame_num). With "play", the first sighting of a row
        // with no end time is downloaded at once, to see whether the station sends a recording still being written.
        "watch" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                b.devices()
                val sn = args[1]
                val until = System.currentTimeMillis() + (args.getOrNull(2)?.toLong() ?: 10) * 60_000
                val play = args.getOrNull(3) == "play"
                val seen = HashMap<String, String>()
                val tried = HashSet<String>()
                fun mask(s: String?) = s?.let { "…" + it.takeLast(4) } ?: "?"
                var first = true
                while (System.currentTimeMillis() < until) {
                    val day = dev.eufyfix.core.api.HomeTime.today().format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
                    val t = System.currentTimeMillis()
                    val rows = runCatching { b.db.stationDay(sn, day, fresh = true).first }.getOrElse { println("read failed: ${it.message}"); emptyList() }
                    val now = dev.eufyfix.core.api.HomeTime.now().format(java.time.format.DateTimeFormatter.ofPattern("HH:mm:ss"))
                    for (r in rows) {
                        val id = dev.eufyfix.core.direct.StationDb.recordId(r)
                        val o = r as? JsonObject ?: continue
                        fun f(k: String) = (o[k] as? JsonPrimitive)?.content
                        val sig = "${f("start_time")}|${f("end_time")}|${f("frame_num")}|${f("write_status")}|${f("storage_status")}|${f("storage_path")?.takeLast(30)}"
                        if (seen[id] == sig) continue
                        val was = seen[id]
                        seen[id] = sig
                        if (first) continue
                        println("[$now, read ${System.currentTimeMillis() - t} ms] ${if (was == null) "NEW" else "CHANGED"} $id cam=${mask(f("device_sn"))} start=${f("start_time")} end=${f("end_time")} frames=${f("frame_num")} write=${f("write_status")} storage=${f("storage_status")} upd=${f("update_time")} path=…${f("storage_path")?.takeLast(36)}")
                        if (was == null) println("    keys: ${o.keys.joinToString(",")}")
                        val unfinished = f("end_time").let { it.isNullOrEmpty() || it.startsWith("0000") }
                        if (play && unfinished && tried.add(id)) {
                            val dsn = f("device_sn") ?: continue
                            val sink = CaptureSink(null)
                            sink.t0 = System.currentTimeMillis()
                            val h = b.eventPlayback(dsn, id, sink)
                            sink.done.await(90, java.util.concurrent.TimeUnit.SECONDS)
                            h.close()
                            sink.report("in-progress $id", System.currentTimeMillis() - sink.t0)
                        }
                    }
                    if (first) println("watching ${rows.size} rows of $day (newest: ${rows.mapNotNull { (it as? JsonObject)?.get("start_time")?.let { s -> (s as? JsonPrimitive)?.content } }.maxOrNull()})")
                    first = false
                    kotlinx.coroutines.delay(2_000)
                }
            }
        }
        // underway <camera sn> [minutes]: wait for a recording to start (the file of the last second exists), then, as a
        // notification would 4 s later, play it with recordingUnderWay (path found by its sweep) and report the timeline.
        "crtable" -> CrScan.table(store, args[1], args.getOrNull(2)?.toInt() ?: 10000, args.getOrNull(3)?.toLong() ?: 1800)
        "crplay" -> CrScan.play(store, args[1], args[2], args.getOrNull(3)?.toLong() ?: 30_000, args.getOrNull(4))
        "crpath" -> CrScan.paths(store, args[1], args[2])
        "crsweep" -> CrScan.sweep(store, args[1], args[2], args[3].toLong(), args[4].toLong(), args.getOrNull(5)?.toLong() ?: 1)
        "crscan" -> CrScan.run(store, args[1], args.getOrNull(2)?.toLong() ?: 300)
        "underway" -> DirectBackend(store, log = { if (it.startsWith("[event")) println(it) }).use { b ->
            runBlocking {
                b.devices()
                val sn = args[1]
                val until = System.currentTimeMillis() + (args.getOrNull(2)?.toLong() ?: 15) * 60_000
                val ch = b.cameraChannel(sn)
                val day = dev.eufyfix.core.api.HomeTime.today().format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
                val last = b.db.stationDay(sn, day).first.mapNotNull { ((it as JsonObject)["storage_path"] as? JsonPrimitive)?.content }.first { it.contains("/Camera") }
                val folder = last.substringBefore("/Camera") + "/Camera%02d".format(ch)
                val s = b.controlSession(sn)
                val answer = java.util.concurrent.atomic.AtomicReference<kotlinx.coroutines.CompletableDeferred<Int>?>(null)
                s.frameListeners += { f -> if (f.commandId == dev.eufyfix.core.direct.Cmd.DOWNLOAD_VIDEO && f.channel == ch && f.dataType == 0 && f.data.size >= 4) answer.get()?.complete((f.data[0].toInt() and 0xFF) or ((f.data[1].toInt() and 0xFF) shl 8) or ((f.data[2].toInt() and 0xFF) shl 16) or (f.data[3].toInt() shl 24)) }
                val fmt = java.time.format.DateTimeFormatter.ofPattern("yyyyMMddHHmmss")
                println("waiting for a recording in $folder")
                var startSec = 0L
                while (startSec == 0L && System.currentTimeMillis() < until) {
                    val sec = System.currentTimeMillis() / 1000 - 1
                    val st = java.time.Instant.ofEpochSecond(sec).atZone(dev.eufyfix.core.api.HomeTime.zone).format(fmt)
                    val d = kotlinx.coroutines.CompletableDeferred<Int>(); answer.set(d)
                    s.sendStringPair(dev.eufyfix.core.direct.Cmd.DOWNLOAD_VIDEO, "$folder/${st.take(6)}/$st/$st.zxvideo", s.adminUserId, ch)
                    val code = kotlinx.coroutines.withTimeoutOrNull(1_500) { d.await() }
                    if (code == 0) { startSec = sec; s.sendIntString(dev.eufyfix.core.direct.Cmd.DOWNLOAD_CANCEL, ch, 0, s.adminUserId, ch) }
                    else kotlinx.coroutines.delay(maxOf(50L, 1000 - System.currentTimeMillis() % 1000 + 50))
                }
                if (startSec == 0L) { println("no recording started"); return@runBlocking }
                println("recording started at ${java.time.Instant.ofEpochSecond(startSec).atZone(dev.eufyfix.core.api.HomeTime.zone).toLocalTime()}; opening 4 s later as a notification would")
                kotlinx.coroutines.delay(4_000)
                val sink = CaptureSink(null)
                val t0 = System.currentTimeMillis(); sink.t0 = t0
                val perSec = java.util.TreeMap<Long, String>()
                sink.onVideoHook = { key, ts, _, _, _ ->
                    val k = (System.currentTimeMillis() - t0) / 1000
                    perSec.merge(k, "1|${System.currentTimeMillis() - ts}") { a, _ -> "${a.substringBefore('|').toInt() + 1}|${System.currentTimeMillis() - ts}" }
                }
                val h = b.recordingUnderWay(sn, null, startSec + 4, sink)
                sink.done.await(4, java.util.concurrent.TimeUnit.MINUTES)
                h.close()
                sink.report("under way", System.currentTimeMillis() - t0)
                println("  per second of wall time: frames|lag behind real time (ms) of the newest: ${perSec.entries.joinToString(" ") { "${it.key}:${it.value}" }}")
            }
        }
        "thumb" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                val t0 = System.currentTimeMillis()
                val p = b.latestPicture(args[1])
                println("picture: ${p?.jpeg?.size} bytes, taken ${p?.takenAt}, ${System.currentTimeMillis() - t0} ms, jpeg=${p?.jpeg?.let { it.size > 3 && it[0] == 0xFF.toByte() && it[1] == 0xD8.toByte() }}")
                args.getOrNull(2)?.let { f -> p?.let { File(f).writeBytes(it.jpeg) } }
            }
        }
        "ranges" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                val from = args[2].toLong(); val to = args[3].toLong()
                val t0 = System.currentTimeMillis()
                val r = b.continuousRanges(args[1], from, to)
                println("${r.size} ranges in ${System.currentTimeMillis() - t0} ms: ${r.joinToString { "${it.startSec}-${it.endSec}" }}")
            }
        }
        "playback" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            // playback <sn> <unixSec> <script> [outfile]; script = comma list of steps:
            //   w<sec> wait · s<n> speed · a0/a1 audio · p pause · r resume · k<sec> seek to t+sec (relative to start) · h<sec> seek+hold
            val sn = args[1]; val t = args[2].toLong()
            val script = args.getOrNull(3) ?: "w8"
            val out = args.getOrNull(4)
            runBlocking { b.devices() }
            val sink = CaptureSink(out)
            var phaseStart = System.currentTimeMillis()
            var phaseFirstTs = 0L; var phaseFrames = 0; var phaseLastTs = 0L; var phaseFirstAt = 0L
            sink.onVideoHook = { _, ts, _, _, _ ->
                if (phaseFrames == 0) { phaseFirstTs = ts; phaseFirstAt = System.currentTimeMillis() }
                phaseFrames++; phaseLastTs = ts
            }
            fun endPhase(name: String) {
                val wall = System.currentTimeMillis() - phaseStart
                val rate = if (phaseLastTs > phaseFirstTs && phaseFirstAt > 0) (phaseLastTs - phaseFirstTs).toDouble() / (System.currentTimeMillis() - phaseFirstAt) else 0.0
                println("  [$name] ${wall} ms: $phaseFrames frames, first after ${if (phaseFirstAt > 0) phaseFirstAt - phaseStart else -1} ms at ${if (phaseFirstTs > 0) (phaseFirstTs / 1000 - t) else -1} s, recorded ${(phaseLastTs - phaseFirstTs)} ms → ${"%.2f".format(rate)}× real time")
                phaseStart = System.currentTimeMillis(); phaseFrames = 0; phaseFirstAt = 0
            }
            val t0 = System.currentTimeMillis()
            sink.t0 = t0
            val h = b.playback(sn, t, sink, speed = 1, audio = true)
            var name = "start"
            for (step in script.split(",")) {
                val arg = step.drop(1)
                when (step[0]) {
                    'w' -> { Thread.sleep((arg.toDouble() * 1000).toLong()); endPhase(name); name = "after $step" }
                    's' -> { h.setSpeed(arg.toInt()); name = "speed $arg" }
                    'a' -> { h.setAudio(arg == "1"); name = "audio $arg" }
                    'p' -> { h.pause(); name = "paused" }
                    'r' -> { h.resume(); name = "resumed" }
                    'k' -> { h.seek((t + arg.toLong()) * 1000); name = "seek +$arg" }
                    'h' -> { h.seek((t + arg.toLong()) * 1000, hold = true); name = "hold +$arg" }
                }
            }
            h.close()
            Thread.sleep(500)
            sink.report("playback", System.currentTimeMillis() - t0)
        }
        else -> println("commands: playback <sn> <unixSec> <script> [out] | raw <out> | devices [out.json] | connect [seconds] | live <sn> <seconds> [outfile] | events <sn> <yyyy-MM-dd> [out.json] | thumb <sn> [out.jpg] | ranges <sn> <from> <to>")
    }
}

private val SECRET_KEYS = Regex("(?i)key|token|secret|password|pwd|psw|rtsp|p2p_conn|app_conn|dsk|license|wifi_pass|ssid")

/** Replace secret-looking values so dumps can be inspected safely. */
internal fun maskSecrets(e: JsonElement, key: String = ""): JsonElement = when (e) {
    is JsonObject -> JsonObject(e.mapValues { (k, v) -> maskSecrets(v, k) })
    is JsonArray -> JsonArray(e.map { maskSecrets(it, key) })
    is JsonPrimitive -> if (e.isString && SECRET_KEYS.containsMatchIn(key) && e.content.isNotEmpty()) JsonPrimitive("***") else e
    else -> e
}
