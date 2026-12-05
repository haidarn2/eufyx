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
    println("eufy-fix core probe: ${args.joinToString(" ")}")
    val sessionFile = File(System.getenv("EUFY_SESSION") ?: "C:/Users/you/Documents/eufy-fix/.eufy-session.json")
    // Read-only: resumed into memory, never written back to the Node server's file.
    val store = MemorySessionStore(FileSessionStore(sessionFile).load())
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
            val stations = dev.eufyfix.core.direct.Stations(cloud) { System.err.println(it) }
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
                val sink = CaptureSink(out)
                val t0 = System.currentTimeMillis()
                sink.t0 = t0
                val h = b.live(sn, sink, audio = true)
                Thread.sleep(secs * 1000L)
                h.close()
                Thread.sleep(800)
                sink.report("live", System.currentTimeMillis() - t0)
            }
        }
        else -> println("commands: raw <out> | devices [out.json] | connect [seconds] | live <sn> <seconds> [outfile]")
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
