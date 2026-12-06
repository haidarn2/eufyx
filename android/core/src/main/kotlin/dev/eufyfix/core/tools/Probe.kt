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
    val sessionFile = File(System.getenv("EUFY_SESSION") ?: "C:/Users/you/Documents/eufy-fix/.eufy-session.json")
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
        "events" -> DirectBackend(store, log = { System.err.println(it) }).use { b ->
            runBlocking {
                val t0 = System.currentTimeMillis()
                val ev = b.events(args[1], args[2])
                println("${ev.size} events in ${System.currentTimeMillis() - t0} ms")
                for (e in ev) println("  ${e.id} ${e.start} → ${e.end.takeLast(8)} ${e.startSec}-${e.endSec} ${e.types}")
                args.getOrNull(3)?.let { f -> File(f).writeText(dev.eufyfix.core.direct.toJson(ev.map { mapOf("id" to it.id, "start" to it.start, "end" to it.end, "startSec" to it.startSec, "endSec" to it.endSec, "types" to it.types) }).toString()) }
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
