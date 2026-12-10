package dev.eufyfix.core.tools

import dev.eufyfix.core.api.SessionStore
import dev.eufyfix.core.api.VideoCodec
import dev.eufyfix.core.direct.AccessUnitAssembler
import dev.eufyfix.core.direct.AnnexB
import dev.eufyfix.core.direct.Cmd
import dev.eufyfix.core.direct.Crypto
import dev.eufyfix.core.direct.DirectBackend
import dev.eufyfix.core.direct.P2PFrame
import dev.eufyfix.core.direct.P2PSession
import dev.eufyfix.core.direct.Stations
import dev.eufyfix.core.direct.VideoFrameDecoder
import dev.eufyfix.core.direct.VideoHeader
import dev.eufyfix.core.direct.base64Lenient
import dev.eufyfix.core.direct.hex
import dev.eufyfix.core.direct.int
import dev.eufyfix.core.direct.jsonString
import dev.eufyfix.core.direct.long
import dev.eufyfix.core.direct.parseJsonOrNull
import dev.eufyfix.core.direct.str
import dev.eufyfix.core.direct.u8
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.io.File
import java.util.concurrent.ConcurrentLinkedQueue

/**
 * Second round of read-only HomeBase probes (`probe research p2 <what> …`; findings in research/probes-2.md).
 *
 * Every command sent here is a read, a stream start/stop, or a playback verb documented in eufy's plugin scripts:
 * no setting is written, nothing moves, nothing is deleted, nothing goes to the cloud except reads. Output is
 * scrubbed: long hex runs and serial numbers are masked; face data and Wi-Fi names are summarised as shapes only.
 * Media dumps (first keyframes, SEI payloads) go only to the directory in EUFY_PROBE_OUT (a scratch folder).
 */
internal object Probes2 {
    private val T0 = System.nanoTime()
    private fun ms(): Long = (System.nanoTime() - T0) / 1_000_000
    private val SERIAL = Regex("\\b(T8[0-9A-Z]{3})[0-9A-Z]{7}([0-9A-Z]{4})\\b")
    fun scrub(s: String) = s.replace(Regex("[A-Fa-f0-9]{24,}"), "***").replace(SERIAL, "$1…$2")
        .replace(Regex("\"(account_id|accountId|account|user_id|admin_user_id|key|user_name|nick_name|name|ssid|SSID|wifi_ssid|password|pwd|email)\":\"[^\"]*\""), "\"$1\":\"***\"")
        .replace(Regex("rtsp://[^\"\\s]*"), "rtsp://***")
    private fun out(s: String) = println("%7d  %s".format(ms(), scrub(s)))
    private val outDir: File? = System.getenv("EUFY_PROBE_OUT")?.let { File(it).apply { mkdirs() } }

    private class Ctx(store: SessionStore, val verbose: Boolean = false) : AutoCloseable {
        val b = DirectBackend(store, log = { if (verbose && !it.contains("<<<")) out(it) })
        init { runBlocking { b.devices() } }
        suspend fun addr(sn: String): Stations.StationAddr = b.stationAddr(sn).let { Stations.StationAddr(it.sn, it.p2pDid, it.lanIp, it.adminUserId, null) }
        suspend fun open(sn: String, label: String): P2PSession {
            val s = b.stations.newSession(addr(sn), label).start()
            s.awaitConnected(8_000)
            s.awaitLevel2(8_000)
            return s
        }
        override fun close() = b.close()
    }

    /** Non-media frames of a session, as text (JSON scrubbed; else command, channel and result code). */
    private class Log(val s: P2PSession, val echo: Boolean = true, val maxLen: Int = 600) : AutoCloseable {
        val lines = ConcurrentLinkedQueue<Triple<Long, P2PFrame, String>>()
        private val l: (P2PFrame) -> Unit = { f ->
            if (f.commandId != Cmd.VIDEO_FRAME && f.commandId != Cmd.AUDIO_FRAME) {
                val text = f.json?.toString() ?: "cmd ${f.commandId} ch${f.channel} dt${f.dataType} sign${f.signCode} ${f.data.size} B code=${s.resultCode(f)}" +
                    (if (f.json == null && s.resultCode(f) == null) " text=" + String(f.data, Charsets.ISO_8859_1).replace(Regex("[^ -~]"), ".").take(160) else "")
                lines += Triple(ms(), f, text)
                if (echo) out("  <- ${f.commandId}/ch${f.channel}: ${text.take(maxLen)}")
            }
        }
        init { s.frameListeners += l }
        override fun close() { s.frameListeners -= l }
    }

    fun run(args: List<String>, store: SessionStore) {
        when (args.getOrNull(0)) {
            "params" -> params(store, args.drop(1))
            "cloudparams" -> cloudParams(store, args[1])
            "lens" -> lens(store, args[1], args[2], args.getOrNull(3)?.toLong() ?: 15_000)
            "liveok" -> liveOk(store, args[1], args.getOrNull(2)?.toInt() ?: 3, args.getOrNull(3)?.toLong() ?: 12_000)
            "sei" -> sei(store, args[1], args.getOrNull(2)?.toLong() ?: 15_000)
            "snap" -> snap(store, args[1], args.drop(2))
            "snapimg" -> snapImg(store, args[1], args[2])
            "pb" -> pb(store, args[1], args[2].toLong(), args[3])
            "listen" -> listen(store, args[1], args.getOrNull(2)?.toLong() ?: 12)
            "recview" -> recView(store, args[1], args[2], args.getOrNull(3)?.toLong() ?: 30_000)
            "stparams" -> stParams(store, args[1], args.getOrNull(2)?.split(",")?.map { it.toInt() }?.toSet())
            "settings", "signal" -> SettingsProbe.run(store, args)
            "ask" -> ask(store, args[1], args[2].toInt(), args.getOrNull(3) ?: "cam", args.getOrNull(4) ?: "set", args.getOrNull(5) ?: "shape")
            else -> println("p2: params <sn…> | cloudparams <sn> | lens <sn> <variants.json> [ms] | liveok <sn> [runs] [ms] | sei <sn> [ms] | snap <sn> <cond.json…> | snapimg <sn> <file> | pb <sn> <beginSec> <script> | listen <sn> [minutes] | stparams <sn> [ids] | ask <sn> <1194|1195|1405|1433> [cam|hb|<ch>] [set|set3|setnull|void|int] [shape|values]")
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Shapes: field names, types and counts, never personal values.

    /** A JSON shape: objects by key, arrays as count × first element, leaves as their type (numbers shown when [values]). */
    fun shape(e: JsonElement?, values: Boolean, depth: Int = 0): String {
        if (depth > 6) return "…"
        return when (e) {
            null, JsonNull -> "null"
            is JsonObject -> e.entries.joinToString(", ", "{", "}") { (k, v) -> "$k: ${shape(v, values, depth + 1)}" }
            is JsonArray -> if (e.isEmpty()) "[]"
                // database answers: one entry per table, show them all (with the table's name)
                else if (e.all { (it as? JsonObject)?.containsKey("table_name") == true }) e.joinToString(", ", "[", "]") { t -> "${(t as JsonObject)["table_name"].str}: ${shape(t["payload"], values, depth + 1)}" }
                else "[${e.size}× ${shape(e[0], values, depth + 1)}]"
            is JsonPrimitive -> when {
                e.isString -> {
                    val c = e.content
                    val inner = if (c.startsWith("{") || c.startsWith("[")) parseJsonOrNull(c) else null
                    when {
                        inner != null -> "json${shape(inner, values, depth + 1)}"
                        values && c.length <= 12 && Regex("^[0-9.:,\\-]*$").matches(c) -> "\"$c\""
                        else -> "str(${c.length})"
                    }
                }
                e.content == "true" || e.content == "false" -> if (values) e.content else "bool"
                else -> if (values) e.content else "num"
            }
        }
    }

    /** A param value for display: base64 or JSON opened; free text masked unless short and plainly an enum/number. */
    fun paramText(v: String, depth: Int = 0): String {
        val t = v.trim()
        parseJsonOrNull(t)?.let { if (it is JsonObject || it is JsonArray) return "json " + leafSafe(it) }
        if (depth < 2 && t.length >= 4 && t.length % 4 == 0 && Regex("^[A-Za-z0-9+/]+=*$").matches(t)) {
            try {
                val dec = String(base64Lenient(t), Charsets.UTF_8)
                if (dec.isNotEmpty() && dec.all { it.code in 0x20..0x7e }) return "b64 " + paramText(dec, depth + 1)
            } catch (_: Exception) {}
        }
        return if (Regex("^-?[0-9.]{0,12}$").matches(t) || Regex("^[a-z_]{1,12}$").matches(t)) "\"$t\"" else "str(${t.length})"
    }

    /** JSON with numbers/bools kept and strings masked unless short numeric/enum-like. */
    private fun leafSafe(e: JsonElement, depth: Int = 0): String = when {
        depth > (System.getenv("EUFY_DEPTH")?.toIntOrNull() ?: 6) -> "…"
        e is JsonObject -> e.entries.joinToString(",", "{", "}") { (k, v) -> "$k:${leafSafe(v, depth + 1)}" }
        e is JsonArray -> if (e.size > 12) "[${e.size}× ${leafSafe(e[0], depth + 1)}]" else e.joinToString(",", "[", "]") { leafSafe(it, depth + 1) }
        e is JsonPrimitive && e.isString -> e.content.let { c -> if (Regex("^-?[0-9.:]{0,14}$").matches(c) || Regex("^[A-Za-z_]{1,12}$").matches(c)) "\"$c\"" else "str(${c.length})" }
        else -> e.toString()
    }

    // ---------------------------------------------------------------------------------------------
    // Q9: params already in the device list (cloud get_device_param_list, read-only)

    private fun params(store: SessionStore, args: List<String>) = Ctx(store).use { c ->
        runBlocking {
            val ids = args.lastOrNull()?.takeIf { it.startsWith("ids=") }?.removePrefix("ids=")?.split(",")?.map { it.toInt() }?.toSet()
            for (sn in args.filter { !it.startsWith("ids=") }) {
                val i = c.b.info(sn)
                out("== ${sn} ${i.model} ch=${i.channel}: ${i.params.size} params; props=${i.device.props.keys.size}")
                for ((k, v) in i.params.toSortedMap()) if (ids == null || k in ids) out("  $k = ${paramText(v)}")
                val top = i.raw.keys.filter { it != "params" && it != "member" }.joinToString(",")
                out("  record fields: $top")
                if (ids == null) for (k in listOf("device_model", "main_sw_version", "sec_sw_version", "status", "wifi_rssi", "device_channel")) out("  rec.$k = ${i.raw[k]?.let { paramText(it.str ?: it.toString()) }}")
                out("  props: ${i.device.props.entries.joinToString(", ") { "${it.key}=${it.value.toString().let { v -> if (v.length > 24) "…" else v }}" }}")
            }
        }
    }

    /** `v3/app/get_devs_params` (read-only; the counterpart of the upload the app does after a setting write). */
    private fun cloudParams(store: SessionStore, sn: String) = Ctx(store).use { c ->
        runBlocking {
            val i = c.b.info(sn)
            val cloud = DirectBackend::class.java.getDeclaredField("cloud").apply { isAccessible = true }.get(c.b)
            val host = cloud.javaClass.getDeclaredMethod("securityAppHost").apply { isAccessible = true }.invoke(cloud) as String
            val m = cloud.javaClass.declaredMethods.first { it.name == "postSignedBlocking" && it.parameterCount == 6 }.apply { isAccessible = true }
            for (body in listOf(mapOf("device_sn" to sn, "station_sn" to i.stationSn), mapOf("devices" to listOf(mapOf("device_sn" to sn, "station_sn" to i.stationSn))))) {
                try {
                    val r = m.invoke(cloud, host, "/v3/app/get_devs_params", body, true, false, emptyMap<String, String>()) as JsonElement?
                    out("get_devs_params ${body.keys}: shape ${shape(r, false).take(800)}")
                    val list = (r as? JsonObject)?.get("params") as? JsonArray ?: (r as? JsonArray)
                    list?.forEach { p -> val o = p as? JsonObject; out("  ${o?.get("param_type")} = ${o?.get("param_value")?.str?.let { paramText(it) }}") }
                } catch (e: Exception) { out("get_devs_params ${body.keys}: ${(e.cause ?: e).message?.take(200)}") }
            }
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Live with a custom start payload (Q1 lens, Q5 SEI, Q6 1427)

    private class Unit2(val at: Long, val key: Boolean, val wire: Int, val bytes: Int, val w: Int, val h: Int, val nals: List<Int>, val stamp: Long)

    /** A live stream on its own session with an arbitrary start payload; decodes enough to see geometry, NAL types and SEI. */
    private class ProbeLive(val s: P2PSession, val ch: Int, val extra: Map<String, Any?>, val tag: String) {
        val ecc = Crypto.generateEc()
        val dec = VideoFrameDecoder(ecc.privateKey)
        val asm = AccessUnitAssembler(intArrayOf(AccessUnitAssembler.HB2_CHUNK, AccessUnitAssembler.HB3_CHUNK)) { }
        var codec: VideoCodec = VideoCodec.H265
        var geometry: Pair<Int, Int>? = null
        val units = ConcurrentLinkedQueue<Unit2>()
        var wireBytes = 0L
        var wireFrames = 0
        var audio = 0
        var startAt = 0L
        var lastStart = 0L
        var firstKeyData: ByteArray? = null
        var lastKeyData: ByteArray? = null
        var midKeyData: ByteArray? = null
        val sei = ArrayList<ByteArray>()
        var seiCount = 0
        var onFirst: (() -> Unit)? = null
        var plainKeys = 0
        private val l: (P2PFrame) -> Unit = { f -> if (f.channel == ch) onFrame(f) }

        fun start() {
            s.frameListeners += l
            startAt = ms()
            send()
        }
        fun send() {
            lastStart = ms()
            val p = linkedMapOf<String, Any?>("ClientOS" to "IOS", "accountId" to s.adminUserId, "camera_type" to 0, "entrytype" to 0,
                "key" to ecc.publicUncompressed.hex(1, 64), "streamtype" to 2)
            p.putAll(extra.filterKeys { it != "_drop" })
            (extra["_drop"] as? List<*>)?.forEach { p.remove(it as String) }
            s.sendMediaPayloadLevel2(Cmd.START_REALTIME_MEDIA, ch, p)
        }
        /** Re-send the start every 3 s until video, as LiveStream does. */
        fun tick() { if (units.isEmpty() && ms() - lastStart >= 3000) send() }
        fun stop() {
            s.sendMediaPayloadLevel2(Cmd.STOP_REALTIME_MEDIA, ch, emptyMap<String, Any>())
            s.frameListeners -= l
        }

        private fun onFrame(f: P2PFrame) {
            if (f.commandId == Cmd.AUDIO_FRAME) { audio++; return }
            if (f.commandId != Cmd.VIDEO_FRAME) return
            wireBytes += f.raw.size; wireFrames++
            val r = f.raw
            val hw = if (r.size >= 22) VideoHeader.width(r) else 0
            val hh = if (r.size >= 22) VideoHeader.height(r) else 0
            val st = if (r.size >= 22) VideoHeader.stamp48(r) else 0
            val u = asm.push(r) { p ->
                dec.decode(p) ?: run {
                    val len = VideoHeader.payloadLength(p)
                    val end = minOf(p.size, 22 + len)
                    if (end - 22 >= 4 && p[22] == 0.toByte() && p[23] == 0.toByte()) { if (VideoHeader.keyframe(p)) plainKeys++; p.copyOfRange(22, end) } else null
                }
            } ?: return
            val data = u.data
            if (u.keyframe) {
                AnnexB.sniffCodec(data)?.let { codec = it }
                AnnexB.paramSets(data)?.sps?.lastOrNull()?.let { AnnexB.geometry(codec, it) }?.let { geometry = it }
                if (firstKeyData == null) firstKeyData = data
                lastKeyData = data
                if (midKeyData == null && ms() - startAt >= 8000) midKeyData = data
            }
            val nals = ArrayList<Int>()
            for (o in AnnexB.nalStarts(data)) {
                if (o >= data.size) continue
                val t = if (codec == VideoCodec.H265) (data.u8(o) shr 1) and 0x3f else data.u8(o) and 0x1f
                nals += t
                val isSei = if (codec == VideoCodec.H265) t == 39 || t == 40 else t == 6
                if (isSei) {
                    seiCount++
                    if (sei.size < 40) {
                        var end = data.size
                        for (o2 in AnnexB.nalStarts(data)) if (o2 > o) { end = o2 - 3; break }
                        sei += data.copyOfRange(o, minOf(end, o + 4096))
                    }
                }
            }
            val wasEmpty = units.isEmpty()
            units += Unit2(ms(), u.keyframe, r.size, data.size, hw, hh, nals, st)
            if (wasEmpty) onFirst?.invoke()
        }

        fun report(label: String, steadyFromMs: Long = 3000) {
            val v = units.toList()
            if (v.isEmpty()) { out("$label: NO VIDEO (wire frames $wireFrames)"); return }
            val keys = v.filter { it.key }
            val span = (v.last().at - v.first().at).coerceAtLeast(1)
            val steady = v.filter { it.at - v.first().at >= steadyFromMs }
            val sSpan = if (steady.size > 1) (steady.last().at - steady.first().at).coerceAtLeast(1) else 1
            val gaps = v.zipWithNext { a, b -> b.at - a.at }
            val stamps = v.map { it.stamp }.filter { it > 0 }
            val stampSpan = if (stamps.size > 1) stamps.last() - stamps.first() else 0
            val nalCounts = v.flatMap { it.nals }.groupingBy { it }.eachCount().toSortedMap()
            out("$label: first frame +${v.first().at - startAt} ms (key=${v.first().key}), ${v.size} units (${keys.size} key) in $span ms; " +
                "${"%.1f".format((v.size - 1) * 1000.0 / span)} fps arrival, ${if (stampSpan in 1..3_600_000) "%.1f".format((stamps.size - 1) * 1000.0 / stampSpan) else "-"} fps stamp; " +
                "avg ${v.sumOf { it.wire.toLong() } * 1000 / span / 1024} KiB/s (${v.sumOf { it.wire.toLong() } * 8 / span} kbit/s), steady (after ${steadyFromMs / 1000} s) ${steady.sumOf { it.wire.toLong() } * 8 / sSpan} kbit/s; " +
                "codec $codec SPS ${geometry?.let { "${it.first}x${it.second}" }} hdr ${v.groupingBy { "${it.w}x${it.h}" }.eachCount()}; " +
                "res changes ${v.zipWithNext().filter { (a, b) -> a.w != b.w || a.h != b.h }.map { (_, b) -> "+${b.at - startAt}ms→${b.w}x${b.h}" }.take(6)}; " +
                "key sizes KiB ${keys.take(8).map { it.wire / 1024 }}; key gaps ms ${keys.zipWithNext { a, b -> b.stamp - a.stamp }.take(6)}; max gap ${gaps.maxOrNull()} ms, gaps>500ms ${gaps.count { it > 500 }}; audio $audio; plainKeys $plainKeys; NAL types $nalCounts; SEI $seiCount")
        }

        fun dump(name: String) {
            val d = outDir ?: return
            val ext = if (codec == VideoCodec.H265) "h265" else "h264"
            firstKeyData?.let { File(d, "$name.$ext").writeBytes(it) }
            midKeyData?.let { File(d, "$name-mid.$ext").writeBytes(it) }
            lastKeyData?.let { File(d, "$name-last.$ext").writeBytes(it) }
        }
    }

    private suspend fun runLive(c: Ctx, sn: String, extra: Map<String, Any?>, runMs: Long, tag: String, switchAt: Pair<Long, Int>? = null, liveOk: Boolean = false, dumpName: String? = null): ProbeLive {
        val ch = c.b.cameraChannel(sn)
        val s = c.open(sn, tag)
        val log = Log(s, echo = true, maxLen = 300)
        val p = ProbeLive(s, ch, extra, tag)
        var okSentAt = -1L
        if (liveOk) p.onFirst = {
            okSentAt = ms()
            s.sendControlLevel2(1427, ch, emptyMap<String, Any>(), mValue3 = 0)
        }
        p.start()
        var switched = false
        val end = ms() + runMs
        while (ms() < end) {
            p.tick()
            if (switchAt != null && !switched && p.units.isNotEmpty() && ms() - p.units.first().at >= switchAt.first) {
                switched = true
                out("  -> 1350/6202 {camera_id:${switchAt.second}, channel_id:$ch, msgType:16} at +${ms() - p.startAt} ms")
                s.sendControlLevel2(6202, ch, linkedMapOf("camera_id" to switchAt.second, "channel_id" to ch, "msgType" to 16), mValue3 = 0)
            }
            delay(50)
        }
        p.stop()
        delay(600)
        log.close()
        p.report("$tag ${jsonString(extra.mapValues { if (it.key == "accountId") "***" else it.value })}")
        if (switchAt != null) {
            val t = p.units.firstOrNull()?.at ?: 0
            val before = p.units.filter { it.at - t < switchAt.first }.map { "${it.w}x${it.h}" }.distinct()
            val after = p.units.filter { it.at - t >= switchAt.first + 200 }
            out("  6202: before ${before}; after: ${after.groupingBy { "${it.w}x${it.h}" }.eachCount()} first key after switch +${after.firstOrNull { it.key }?.let { it.at - t - switchAt.first }} ms")
        }
        if (liveOk) out("  1427 sent at +${okSentAt - p.startAt} ms; answers after it: ${log.lines.filter { it.first >= okSentAt }.map { it.third.take(120) }.take(4)}")
        if (dumpName != null) p.dump(dumpName)
        s.close("probe done")
        delay(400)
        return p
    }

    /** Q1: one start payload per line of the variants file (JSON object; keys `_switch` [afterMs, cameraId], `_name`). */
    private fun lens(store: SessionStore, sn: String, variantsFile: String, runMs: Long) = Ctx(store).use { c ->
        runBlocking {
            val lines = File(variantsFile).readLines().map { it.trim() }.filter { it.startsWith("{") }
            for ((i, line) in lines.withIndex()) {
                val o = parseJsonOrNull(line) as JsonObject
                val sw = (o["_switch"] as? JsonArray)?.let { it[0].long!! to it[1].int!! }
                val name = o["_name"]?.str ?: "v$i"
                val extra = o.filterKeys { !it.startsWith("_") || it == "_drop" }.mapValues { fromJson(it.value) }
                runLive(c, sn, extra, runMs, name, switchAt = sw, dumpName = "lens-$name")
                delay(3000)
            }
        }
    }

    private fun fromJson(e: JsonElement): Any? = when (e) {
        is JsonNull -> null
        is JsonPrimitive -> if (e.isString) e.content else e.content.toLongOrNull() ?: e.content.toDoubleOrNull() ?: e.content.toBooleanStrictOrNull()
        is JsonArray -> e.map { fromJson(it) }
        is JsonObject -> e.mapValues { fromJson(it.value) }
    }

    /** Q6: alternate plain starts and starts followed by 1350/1427 once after the first frame. */
    private fun liveOk(store: SessionStore, sn: String, runs: Int, runMs: Long) = Ctx(store).use { c ->
        runBlocking {
            for (i in 1..runs) for (ok in listOf(false, true)) {
                runLive(c, sn, emptyMap(), runMs, if (ok) "with1427#$i" else "plain#$i", liveOk = ok)
                delay(3000)
            }
        }
    }

    /** Q5: scan live units for SEI and dump a few payloads (hex + printable text) into EUFY_PROBE_OUT. */
    private fun sei(store: SessionStore, sn: String, runMs: Long) = Ctx(store).use { c ->
        runBlocking {
            val p = runLive(c, sn, emptyMap(), runMs, "sei-${sn.takeLast(4)}")
            val d = outDir
            if (p.sei.isNotEmpty()) {
                for ((i, n) in p.sei.take(6).withIndex()) out("  SEI#$i ${n.size} B: ${n.hex(0, minOf(n.size, 48))} | ${String(n, Charsets.ISO_8859_1).replace(Regex("[^ -~]"), ".").take(200)}")
                if (d != null) File(d, "sei-${sn.takeLast(4)}.txt").writeText(p.sei.joinToString("\n") { n -> n.hex() + "\n  " + String(n, Charsets.ISO_8859_1).replace(Regex("[^ -~]"), ".") })
            }
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Q2: snapshot timeline stills

    /** Inner database commands this probe may send: reads only (10011 album list, 10066 query by condition). */
    private val DB_READS = setOf(10011, 10066)

    private fun snap(store: SessionStore, sn: String, conds: List<String>) = Ctx(store).use { c ->
        runBlocking {
            val s = c.b.controlSession(sn)
            for (cond in conds) {
                val log = Log(s, echo = false)
                val q = fromJson(parseJsonOrNull(cond) ?: JsonObject(emptyMap()))
                val t = ms()
                val innerCmd = System.getenv("EUFY_INNER")?.toInt() ?: 10066
                require(innerCmd in DB_READS) { "only the database reads $DB_READS" }
                val inner = linkedMapOf<String, Any?>("cmd" to innerCmd, "table" to (System.getenv("EUFY_TABLE") ?: "snapshot_pic_info"), "payload" to q, "transaction" to System.currentTimeMillis().toString())
                s.sendDatabase(jsonString(linkedMapOf("account_id" to s.adminUserId, "cmd" to Cmd.DATABASE, "mChannel" to 255, "mValue3" to 0, "payload" to inner)), 255)
                delay(4000)
                log.close()
                out("query ${scrub(cond)}: ${log.lines.size} frames")
                // Answers can come in chunks: join the text of 1306/1351 frames.
                val text = log.lines.filter { it.second.commandId != Cmd.CAMERA_INFO }.joinToString("") { (_, f, txt) -> if (f.json == null && (f.commandId == Cmd.DATABASE || f.commandId == Cmd.NOTIFY_PAYLOAD || f.commandId == Cmd.SET_PAYLOAD)) String(f.data, Charsets.UTF_8) else txt }
                out("  +${log.lines.firstOrNull { it.second.commandId != Cmd.CAMERA_INFO }?.first?.minus(t)} ms, ${text.length} chars: ${text.take(System.getenv("EUFY_SHOW")?.toInt() ?: 1500)}")
                val a = text.indexOf('{'); val z = text.lastIndexOf('}')
                val j = if (a >= 0 && z > a) parseJsonOrNull(text.substring(a, z + 1)) else null
                if (j != null) out("  shape: ${shape(j, System.getenv("EUFY_SHOW") != "0").take(System.getenv("EUFY_SHAPE")?.toInt() ?: 1500)}")
                delay(800)
            }
        }
    }

    private fun snapImg(store: SessionStore, sn: String, file: String) = Ctx(store).use { c ->
        runBlocking {
            val s = c.b.controlSession(sn)
            val t = ms()
            try {
                val img = s.requestImage(file, 15_000)
                out("image: ${img.size} B in ${ms() - t} ms, jpeg=${img.size > 2 && img[0] == 0xFF.toByte() && img[1] == 0xD8.toByte()}")
                outDir?.let { File(it, "snapshot-still.jpg").writeBytes(img) }
            } catch (e: Exception) { out("image failed after ${ms() - t} ms: ${e.message}") }
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Q3: 24/7 playback verbs on 1700/6001

    /**
     * Script steps (comma separated): `w<ms>` wait; `seek<+s>` cmd:5 with begin_time = begin + s; `restart<+s>` cmd:1 then
     * cmd:0 at begin + s; `play<+s>` cmd:0 at begin + s with no pause before it; `pause` cmd:1 with every open field repeated; `resume` cmd:2 likewise; `stop` cmd:1 (today's form); `fresh` closes this session (no stop sent) and carries on on a new one.
     * Runs on its own session, which is closed at the end (that ends any feed still open).
     */
    private fun pb(store: SessionStore, sn: String, begin: Long, script: String) = Ctx(store).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            var s = c.open(sn, "pb")
            var log = Log(s, echo = true, maxLen = 300)
            class V(val at: Long, val stamp: Long, val key: Boolean, val size: Int)
            val vids = ConcurrentLinkedQueue<V>()
            val l: (P2PFrame) -> Unit = { f -> if (f.commandId == Cmd.VIDEO_FRAME && f.raw.size >= 22) vids += V(ms(), VideoHeader.stamp48(f.raw), VideoHeader.keyframe(f.raw), f.raw.size) }
            s.frameListeners += l
            fun open(bt: Long, cmd: Int = 0) = linkedMapOf<String, Any?>("play_type" to 0, "cmd" to cmd, "begin_time" to bt, "device_sn" to sn, "file_path" to "", "play_speed" to 1, "session_id" to 125, "index" to 0, "sensor_id" to 0, "key" to null)
            fun send(d: Map<String, Any?>) = s.sendRawLevel2(jsonString(linkedMapOf("commandType" to 6001, "data" to d)), ch, Cmd.CONTROL_PAYLOAD)
            var cur = begin
            var phaseName = "open @0"
            var phaseAt = ms()
            fun endPhase() {
                val v = vids.filter { it.at >= phaseAt }
                val first = v.firstOrNull()
                val firstKey = v.firstOrNull { it.key }
                val atTarget = v.firstOrNull { kotlin.math.abs(it.stamp / 1000 - cur) <= 20 }
                val keyAtTarget = v.firstOrNull { it.key && kotlin.math.abs(it.stamp / 1000 - cur) <= 20 }
                out("[$phaseName] target ${cur - begin} s: first frame there +${atTarget?.let { it.at - phaseAt }} ms, keyframe there +${keyAtTarget?.let { it.at - phaseAt }} ms")
                out("[$phaseName] ${ms() - phaseAt} ms: ${v.size} frames (${v.count { it.key }} key), first +${first?.let { it.at - phaseAt }} ms at ${first?.let { it.stamp / 1000 - begin }} s, first key +${firstKey?.let { it.at - phaseAt }} ms at ${firstKey?.let { it.stamp / 1000 - begin }} s, last at ${v.lastOrNull()?.let { it.stamp / 1000 - begin }} s; footage ${if (v.size > 1) v.last().stamp - v.first().stamp else 0} ms")
            }
            out("open 24/7 at $begin (${begin % 300} s into its file)")
            send(open(begin))
            for (step in script.split(",")) {
                when {
                    step.startsWith("w") -> { delay(step.drop(1).toLong()); endPhase() }
                    step.startsWith("seek") && step.drop(4).toLongOrNull() != null -> { val off = step.drop(4).toLong(); cur = begin + off; phaseName = "cmd5 seek +$off"; phaseAt = ms(); send(open(cur, 5)) }
                    step.startsWith("restart") -> { val off = step.drop(7).toLong(); cur = begin + off; phaseName = "restart +$off"; phaseAt = ms()
                        send(linkedMapOf("cmd" to 1, "play_type" to 0, "device_sn" to sn, "play_speed" to 1, "session_id" to 125, "sensor_id" to 0)); send(open(cur)) }
                    step.startsWith("seekr") -> { val off = step.drop(5).toLong(); phaseName = "cmd5 begin_time=$off (relative)"; phaseAt = ms(); send(open(off, 5)) }
                    step.startsWith("seekms") -> { val off = step.drop(6).toLong(); cur = begin + off; phaseName = "cmd5 begin_time ms +$off"; phaseAt = ms(); send(open(cur * 1000, 5)) }
                    step.startsWith("play") -> { val off = step.drop(4).toLong(); cur = begin + off; phaseName = "play +$off (no pause)"; phaseAt = ms(); send(open(cur)) }
                    step == "fresh" -> { s.frameListeners -= l; log.close(); s.close("probe: fresh session"); val t = ms(); s = c.open(sn, "pb2"); log = Log(s, echo = true, maxLen = 300); s.frameListeners += l; out("fresh session in ${ms() - t} ms") }
                    step == "pause" -> { phaseName = "cmd1 pause (fields repeated)"; phaseAt = ms(); send(open(cur, 1)) }
                    step == "resume" -> { phaseName = "cmd2 resume (fields repeated)"; phaseAt = ms(); send(open(cur, 2)) }
                    step == "stop" -> { phaseName = "stop"; phaseAt = ms(); send(linkedMapOf("cmd" to 1, "play_type" to 0, "device_sn" to sn, "play_speed" to 1, "session_id" to 125, "sensor_id" to 0)) }
                }
            }
            send(linkedMapOf("cmd" to 1, "play_type" to 0, "device_sn" to sn, "play_speed" to 1, "session_id" to 125, "sensor_id" to 0))
            delay(1200)
            out("after the final stop: ${vids.count { it.at > ms() - 800 }} frames in the last 800 ms")
            s.frameListeners -= l
            log.close()
            s.close("probe done")
            delay(400)
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Q4: unsolicited frames on an idle control session

    /**
     * APP_CMD_RECORD_VIEW (1350/1025) on its own session: a recording file played the way live is. `path` = a file, or
     * `chase[:minutes]` to wait for a recording to start (CMD_DOWNLOAD_VIDEO sweep on the control session: −111 none,
     * 0 = the file exists), cancel that and open the file still being written. Read-only.
     */
    private fun recView(store: SessionStore, sn: String, path0: String, ms: Long) = Ctx(store).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            var path = path0
            if (path0.startsWith("chase")) {
                val minutes = path0.substringAfter(':', "15").toLong()
                val day = dev.eufyfix.core.api.HomeTime.today().format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
                val last = c.b.db.stationDay(sn, day).first.filter { (it as JsonObject)["device_sn"].str == sn }.mapNotNull { (it as JsonObject)["storage_path"].str }.maxOrNull() ?: error("no row today")
                val prefix = last.split("/").dropLast(2).joinToString("/")
                val ctl = c.b.controlSession(sn)
                val answer = java.util.concurrent.atomic.AtomicReference<kotlinx.coroutines.CompletableDeferred<Int>?>(null)
                ctl.frameListeners += { f -> if (f.commandId == Cmd.DOWNLOAD_VIDEO && f.channel == ch && f.data.size >= 4) answer.get()?.complete((f.data[0].toInt() and 0xFF) or ((f.data[1].toInt() and 0xFF) shl 8) or ((f.data[2].toInt() and 0xFF) shl 16) or (f.data[3].toInt() shl 24)) }
                val fmt14 = java.time.format.DateTimeFormatter.ofPattern("yyyyMMddHHmmss")
                val until = ms() + minutes * 60_000
                out("waiting for a recording on $prefix/…")
                var found: String? = null
                while (found == null && ms() < until) {
                    val sec = System.currentTimeMillis() / 1000 - 1
                    val stamp = java.time.Instant.ofEpochSecond(sec).atZone(java.time.ZoneId.systemDefault()).format(fmt14)
                    val p = "$prefix/$stamp/$stamp.zxvideo"
                    val d = kotlinx.coroutines.CompletableDeferred<Int>(); answer.set(d)
                    ctl.sendStringPair(Cmd.DOWNLOAD_VIDEO, p, ctl.adminUserId, ch)
                    val code = kotlinx.coroutines.withTimeoutOrNull(2_000) { d.await() }
                    if (code == 0) {
                        found = p
                        ctl.sendIntString(Cmd.DOWNLOAD_CANCEL, ch, 0, ctl.adminUserId, ch)
                    } else delay(maxOf(50L, 1000 - System.currentTimeMillis() % 1000 + 50))
                }
                path = found ?: run { out("no recording started"); return@runBlocking }
                out("recording under way: ${path.takeLast(40)}")
            }
            val s = c.open(sn, "recview")
            val log = Log(s, echo = true, maxLen = 300)
            val sink = CaptureSink(System.getenv("EUFY_PROBE_OUT")?.let { "$it/recview" })
            val perSec = java.util.TreeMap<Long, Int>()
            val t0 = ms(); sink.t0 = t0
            sink.onVideoHook = { key, ts, w, h, _ ->
                val k = (ms() - t0) / 1000
                perSec.merge(k, 1, Int::plus)
                if (perSec[k] == 1) out("  +${k}s frame stamp ${java.time.Instant.ofEpochMilli(ts).atZone(java.time.ZoneId.systemDefault()).toLocalTime()} ${w}x$h${if (key) " key" else ""}")
            }
            val live = dev.eufyfix.core.direct.LiveStream(s, ch, sink, true, { out(it) }, recordPath = path).start()
            out("1350/1025 sent for ${path.takeLast(40)}")
            delay(ms)
            live.stop()
            delay(500)
            log.close()
            sink.report("recview", ms() - t0)
            out("frames per second: ${perSec.entries.joinToString(" ") { "${it.key}:${it.value}" }}")
            s.close("probe done")
        }
    }

    private fun listen(store: SessionStore, sn: String, minutes: Long) = Ctx(store).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            val s = c.open(sn, "listen")
            val log = Log(s, echo = true, maxLen = 400)
            val now = System.currentTimeMillis() / 1000
            out("ranges query (1700/6000) for the last hour, once, then idle for $minutes min")
            s.sendRawLevel2(jsonString(linkedMapOf("commandType" to 6000, "data" to linkedMapOf("begin_time" to now - 3600, "end_time" to now + 600, "device_sn" to sn, "sensor_id" to 0))), ch, Cmd.CONTROL_PAYLOAD)
            val end = ms() + minutes * 60_000
            var lastBeat = ms()
            while (ms() < end) {
                delay(1000)
                if (ms() - lastBeat > 60_000) { lastBeat = ms(); out("… alive=${s.isConnected} answering=${s.pathAnswering} frames so far ${log.lines.size}") }
                if (!s.isConnected) { out("session lost: ${s.closeReason}"); break }
            }
            val now2 = System.currentTimeMillis() / 1000
            out("ranges query again")
            s.sendRawLevel2(jsonString(linkedMapOf("commandType" to 6000, "data" to linkedMapOf("begin_time" to now - 3600, "end_time" to now2 + 600, "device_sn" to sn, "sensor_id" to 0))), ch, Cmd.CONTROL_PAYLOAD)
            delay(3000)
            log.close()
            out("non-media frames by command: ${log.lines.groupingBy { "${it.second.commandId}/ch${it.second.channel}" + (it.second.json?.let { j -> "/cmd${(j as? JsonObject)?.get("cmd")}" } ?: "") }.eachCount()}")
            s.close("probe done")
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Q9: the station's own param table, pushed (1103 on channel 255) right after the level-2 key on every session

    private fun stParams(store: SessionStore, sn: String, ids: Set<Int>?) = Ctx(store).use { c ->
        runBlocking {
            val got = kotlinx.coroutines.CompletableDeferred<JsonObject>()
            val i = c.b.info(sn)
            val s = c.b.stations.newSession(c.addr(sn), "st")
            s.frameListeners += { f -> if (f.commandId == Cmd.CAMERA_INFO && f.json is JsonObject && (f.json as JsonObject).containsKey("params")) got.complete(f.json as JsonObject) }
            s.start()
            val j = kotlinx.coroutines.withTimeoutOrNull(10_000) { got.await() }
            s.close("probe done")
            if (j == null) { out("no station table"); return@runBlocking }
            val params = j["params"] as JsonArray
            val bypass = j["db_bypass_str"] as? JsonArray
            out("station table: ${params.size} params, keys of an entry: ${params.flatMap { (it as JsonObject).keys }.groupingBy { it }.eachCount()}; dev_type values ${params.map { (it as JsonObject)["dev_type"].toString() }.groupingBy { it }.eachCount()}; db_bypass_str ${bypass?.size} (by param ${bypass?.map { (it as JsonObject)["param_type"].toString() }?.groupingBy { it }?.eachCount()})")
            val want = ids ?: emptySet()
            for (e in params) {
                val o = e as JsonObject
                val t = o["param_type"].int ?: continue
                if (ids == null || t in want) out("  dev_type=${o["dev_type"]} ${o.filterKeys { it != "dev_type" && it != "param_type" && it != "param_value" }.entries.joinToString(" ") { "${it.key}=${it.value}" }} $t = ${paramText(o["param_value"].str ?: o["param_value"].toString())}")
            }
            if (bypass != null) for (e in bypass) {
                val o = e as JsonObject
                val t = o["param_type"].int ?: continue
                if (t in want && o["channel"].int == i.channel) out("  bypass ch${o["channel"]} $t = ${paramText(o["param_value"].str ?: "")}")
            }
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Q7 / Q8: read-only queries answered by a notify (faces 1194/1195, Wi-Fi signal 1405, channel busy-ness 1433)

    private val ASK_ALLOWED = setOf(1194, 1195, 1405, 1433)

    private fun ask(store: SessionStore, sn: String, cmd: Int, chMode: String, form: String, view: String) = Ctx(store).use { c ->
        require(cmd in ASK_ALLOWED) { "only the read-only queries $ASK_ALLOWED" }
        runBlocking {
            val ch = when (chMode) { "cam" -> c.b.cameraChannel(sn); "hb" -> 0; else -> chMode.toInt() }
            val s = c.b.controlSession(sn)
            val got = ConcurrentLinkedQueue<Pair<Long, P2PFrame>>()
            val l: (P2PFrame) -> Unit = { f -> if (f.commandId != Cmd.VIDEO_FRAME && f.commandId != Cmd.AUDIO_FRAME) got += ms() to f }
            s.frameListeners += l
            val t = ms()
            when (form) {
                "set" -> s.sendControlLevel2(cmd, ch, emptyMap<String, Any>(), mValue3 = 0)
                "set3" -> s.sendControlLevel2(cmd, ch, emptyMap<String, Any>(), mValue3 = cmd)
                "setnull" -> s.sendControlLevel2(cmd, ch, null, mValue3 = 0)
                "void" -> s.sendCommand(cmd, ch)
                "int" -> s.sendIntString(cmd, 0, 0, s.adminUserId, ch)
            }
            delay(System.getenv("EUFY_WAIT")?.toLong() ?: if (cmd == 1405) 15_000 else 6_000)
            s.frameListeners -= l
            out("ask $cmd ch$ch form=$form: ${got.size} frames")
            for ((at, f) in got) {
                val j = f.json
                val desc = if (j != null) (if (view == "values") shape(j, true) else shape(j, false)) else "code=${s.resultCode(f)} ${f.data.size} B"
                out("  +${at - t} ms ${f.commandId}/ch${f.channel}: ${desc.take(2500)}")
                if (j is JsonObject && view == "values" && cmd != 1194 && cmd != 1195) out("     raw: ${scrub(j.toString()).take(1500)}")
                if (j is JsonObject && (cmd == 1194 || cmd == 1195)) {
                    // counts only
                    fun countArrays(e: JsonElement, path: String) {
                        when (e) {
                            is JsonObject -> e.forEach { (k, v) -> countArrays(v, "$path.$k") }
                            is JsonArray -> { out("     array $path: ${e.size} entries"); e.firstOrNull()?.let { countArrays(it, "$path[0]") } }
                            is JsonPrimitive -> if (e.isString && (e.content.startsWith("{") || e.content.startsWith("["))) parseJsonOrNull(e.content)?.let { countArrays(it, "$path(json)") }
                            else -> {}
                        }
                    }
                    countArrays(j, "")
                }
            }
        }
    }
}
