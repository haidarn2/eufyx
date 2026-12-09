package dev.eufyfix.core.tools

import dev.eufyfix.core.api.HomeTime
import dev.eufyfix.core.direct.Cmd
import dev.eufyfix.core.direct.DirectBackend
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/**
 * `crscan <sn> <secondsBack>`: which seconds of the last `secondsBack` have a file at the event-style path
 * (`<drive>/CameraNN/yyyyMM/<stamp>/<stamp>.zxvideo`), next to the event rows listed for them. A file that no event
 * row explains would be a 24/7 file, in the same layout. Read-only: CMD_DOWNLOAD_VIDEO answers −111 for a missing
 * file; a found one is cancelled at once.
 */
internal object CrScan {
    fun run(store: dev.eufyfix.core.api.SessionStore, sn: String, back: Long) = DirectBackend(store, log = {}).use { b ->
        runBlocking {
            b.devices()
            val ch = b.cameraChannel(sn)
            val zone = HomeTime.zone
            val day = HomeTime.today().format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
            val rows = b.db.stationDay(sn, day, fresh = true).first.mapNotNull { it as? JsonObject }
            val sample = rows.mapNotNull { (it["storage_path"] as? JsonPrimitive)?.content }.first { it.contains("/Camera") }
            val folder = sample.substringBefore("/Camera") + "/Camera%02d".format(ch)
            val mine = rows.filter { (it["device_sn"] as? JsonPrimitive)?.content == sn }
                .mapNotNull { r -> (r["storage_path"] as? JsonPrimitive)?.content?.substringAfterLast('/')?.removeSuffix(".zxvideo") }.toSet()
            val s = b.controlSession(sn)
            val answer = java.util.concurrent.atomic.AtomicReference<CompletableDeferred<Int>?>(null)
            s.frameListeners += { f -> if (f.commandId == Cmd.DOWNLOAD_VIDEO && f.channel == ch && f.dataType == 0 && f.data.size >= 4) answer.get()?.complete((f.data[0].toInt() and 0xFF) or ((f.data[1].toInt() and 0xFF) shl 8) or ((f.data[2].toInt() and 0xFF) shl 16) or (f.data[3].toInt() shl 24)) }
            val fmt = java.time.format.DateTimeFormatter.ofPattern("yyyyMMddHHmmss")
            val now = System.currentTimeMillis() / 1000
            val r = b.continuousRanges(sn, now - back - 600, now)
            println("folder Camera%02d; 24/7 saved up to ${now - (r.lastOrNull()?.endSec ?: now)} s ago; ${mine.size} event rows today".format(ch))
            val t0 = System.currentTimeMillis()
            var missing = 0; var odd = 0
            for (sec in now downTo now - back) {
                val st = java.time.Instant.ofEpochSecond(sec).atZone(zone).format(fmt)
                val d = CompletableDeferred<Int>(); answer.set(d)
                s.sendStringPair(Cmd.DOWNLOAD_VIDEO, "$folder/${st.take(6)}/$st/$st.zxvideo", s.adminUserId, ch)
                val code = withTimeoutOrNull(1_500) { d.await() }
                when (code) {
                    -111 -> missing++
                    0 -> {
                        s.sendIntString(Cmd.DOWNLOAD_CANCEL, ch, 0, s.adminUserId, ch)
                        println("  file at -${now - sec} s (${st.substring(8)}): ${if (st in mine) "event row" else "NO event row"}")
                        delay(400)
                    }
                    else -> { odd++; println("  -${now - sec} s: answer $code"); s.sendIntString(Cmd.DOWNLOAD_CANCEL, ch, 0, s.adminUserId, ch); delay(400) }
                }
            }
            println("${back + 1} seconds in ${System.currentTimeMillis() - t0} ms: $missing missing, $odd other")
        }
    }

    /** `crtable <sn> <inner> <secondsBack>`: one read of the station's `file_record_info` table (24/7 files). Read-only. */
    fun table(store: dev.eufyfix.core.api.SessionStore, sn: String, inner: Int, back: Long) = DirectBackend(store, log = {}).use { b ->
        runBlocking {
            b.devices()
            val s = b.controlSession(sn)
            val now = System.currentTimeMillis() / 1000
            for (q in listOf<Any?>(linkedMapOf("device_sn" to sn, "sensor_id" to 0, "start_utc" to (now - back) * 1000, "end_utc" to now * 1000), linkedMapOf("device_sn" to sn))) {
                val t0 = System.currentTimeMillis()
                try {
                    val rows = s.readDatabase("file_record_info", inner, q, 20_000)
                    println("query ${q.toString().replace(sn, "SN")}: ${rows.size} rows in ${System.currentTimeMillis() - t0} ms")
                    rows.firstOrNull()?.let { println("  fields: ${(it as? JsonObject)?.keys}") }
                    for (r in rows.takeLast(4)) println("  " + r.toString().replace(sn, "SN").take(400))
                    if (rows.isNotEmpty()) break
                } catch (e: Exception) { println("query failed in ${System.currentTimeMillis() - t0} ms: ${e.message}") }
            }
            println("now = $now")
        }
    }

    /**
     * `crplay <sn> <begin> <waitMs> [overrides.json]`: one 24/7 play (1700/6001) and how far its frames reach. `begin` is
     * `tail-20`, `tail+5`, `now-25` or unix seconds. Overrides replace open fields (e.g. `{"play_speed":2}`). Prints the
     * raw range answer's shape, then each second: frames so far and the newest stamp against the tail and against now.
     * Read-only: a range query, a play and a pause (`cmd:1`).
     */
    fun play(store: dev.eufyfix.core.api.SessionStore, sn: String, spec: String, waitMs: Long, overrides: String?) = DirectBackend(store, log = {}).use { b ->
        runBlocking {
            b.devices()
            val ch = b.cameraChannel(sn)
            val s = b.controlSession(sn)
            val t0 = System.currentTimeMillis()
            fun at() = "%6d".format(System.currentTimeMillis() - t0)
            val rawRange = java.util.concurrent.atomic.AtomicReference<CompletableDeferred<JsonObject>?>(null)
            val newest = java.util.concurrent.atomic.AtomicLong(0); val oldest = java.util.concurrent.atomic.AtomicLong(0)
            val frames = java.util.concurrent.atomic.AtomicInteger(0); val keys = java.util.concurrent.atomic.AtomicInteger(0); val bytes = java.util.concurrent.atomic.AtomicLong(0)
            val firstAt = java.util.concurrent.atomic.AtomicLong(0)
            s.frameListeners += { f ->
                if (f.commandId == Cmd.VIDEO_FRAME) {
                    if (f.raw.size >= 22) {
                        val st = dev.eufyfix.core.direct.VideoHeader.stamp48(f.raw)
                        if (frames.getAndIncrement() == 0) { oldest.set(st); firstAt.set(System.currentTimeMillis()) }
                        if (st > newest.get()) newest.set(st)
                        if (dev.eufyfix.core.direct.VideoHeader.keyframe(f.raw)) keys.incrementAndGet()
                        bytes.addAndGet(f.raw.size.toLong())
                    }
                } else if (f.commandId != Cmd.AUDIO_FRAME) {
                    val j = f.json as? JsonObject
                    val p = (j?.get("payload") as? JsonObject)
                    if (j != null && (j["cmd"] as? JsonPrimitive)?.content == "6000" && p != null && rawRange.get()?.complete(p) == true) {}
                    else if (f.commandId != 1032 && f.commandId != 1400 && f.commandId != 1103) println("${at()}  <- ${f.commandId}/ch${f.channel}: " + Probes2.scrub(j?.toString() ?: "dt${f.dataType} ${f.data.size} B code=${s.resultCode(f)}").replace(sn, "SN").take(300))
                }
            }
            suspend fun tail(show: Boolean): Long {
                val now = System.currentTimeMillis() / 1000
                val d = CompletableDeferred<JsonObject>(); rawRange.set(d)
                s.sendRawLevel2(dev.eufyfix.core.direct.jsonString(linkedMapOf("commandType" to 6000, "data" to linkedMapOf("begin_time" to now - 1800, "end_time" to now + 600, "device_sn" to sn, "sensor_id" to 0))), ch, Cmd.CONTROL_PAYLOAD)
                val p = withTimeoutOrNull(8_000) { d.await() } ?: error("no range answer")
                if (show) println("${at()}  range answer: " + Probes2.shape(p, true).take(500))
                val vids = (p["videos"] as? kotlinx.serialization.json.JsonArray).orEmpty().mapNotNull { it as? JsonObject }
                if (show) println("${at()}  last ranges: " + vids.takeLast(3).joinToString(" ") { v -> v.entries.joinToString(",", "{", "}") { (k, x) -> if (k == "start_time" || k == "stop_time") "$k:now-${now - ((x as JsonPrimitive).content.toLong())}" else "$k:" + Probes2.scrub(x.toString()).take(60) } })
                return vids.maxOfOrNull { (it["stop_time"] as JsonPrimitive).content.toLong() } ?: error("no ranges")
            }
            val tail0 = tail(true)
            val now0 = System.currentTimeMillis() / 1000
            val begin = when {
                spec.startsWith("tail") -> tail0 + spec.drop(4).ifEmpty { "0" }.toLong()
                spec.startsWith("now") -> now0 + spec.drop(3).ifEmpty { "0" }.toLong()
                else -> spec.toLong()
            }
            val open = linkedMapOf<String, Any?>("play_type" to 0, "cmd" to 0, "begin_time" to begin, "device_sn" to sn, "file_path" to "", "play_speed" to 1, "session_id" to 125, "index" to 0, "sensor_id" to 0, "key" to null)
            overrides?.let { o -> (kotlinx.serialization.json.Json.parseToJsonElement(o) as JsonObject).forEach { (k, v) -> open[k] = when { v is kotlinx.serialization.json.JsonNull -> null; v is JsonPrimitive && v.isString -> v.content.replace("\$SN", sn); v is JsonPrimitive -> v.content.toLong(); else -> error("flat overrides only") } } }
            println("${at()}  tail is ${now0 - tail0} s behind now; play at tail${"%+d".format(begin - tail0)} = now${"%+d".format(begin - now0)}: " + open.filterKeys { it != "device_sn" && it != "begin_time" })
            val sentAt = System.currentTimeMillis()
            s.sendRawLevel2(dev.eufyfix.core.direct.jsonString(linkedMapOf("commandType" to 6001, "data" to open)), ch, Cmd.CONTROL_PAYLOAD)
            var lastN = -1; var quiet = 0
            while (System.currentTimeMillis() - sentAt < waitMs) {
                delay(1000)
                val n = frames.get(); val nowMs = System.currentTimeMillis()
                if (n != lastN || quiet % 10 == 9) println("${at()}  $n frames (${keys.get()} key, ${bytes.get() / 1024} KiB)" + if (n > 0) ", first +${firstAt.get() - sentAt} ms at tail${"%+.1f".format((oldest.get() - tail0 * 1000) / 1000.0)} s; newest tail${"%+.1f".format((newest.get() - tail0 * 1000) / 1000.0)} s = ${"%.1f".format((nowMs - newest.get()) / 1000.0)} s behind now" else "")
                quiet = if (n == lastN) quiet + 1 else 0
                lastN = n
            }
            s.sendRawLevel2(dev.eufyfix.core.direct.jsonString(linkedMapOf("commandType" to 6001, "data" to linkedMapOf("cmd" to 1, "play_type" to open["play_type"], "device_sn" to sn, "play_speed" to 1, "session_id" to 125, "sensor_id" to 0))), ch, Cmd.CONTROL_PAYLOAD)
            delay(800)
            val tail1 = tail(false)
            println("${at()}  stopped. Tail now ${System.currentTimeMillis() / 1000 - tail1} s behind now (moved ${tail1 - tail0} s); newest frame was tail0${"%+.1f".format((newest.get() - tail0 * 1000) / 1000.0)} s, new tail${"%+.1f".format((newest.get() - tail1 * 1000) / 1000.0)} s")
        }
    }

    /**
     * `crpath <sn> <file>`: CMD_DOWNLOAD_VIDEO on each path of a file (one per line; `{drive}`, `{ch}`, `{ch2}`, `{ym}`,
     * `{ymd}`, `{sn}`, `{ev}` = the newest event file today). Prints each answer; a path that opens is cancelled after
     * 300 ms (how much arrived is shown). Read-only.
     */
    fun paths(store: dev.eufyfix.core.api.SessionStore, sn: String, file: String) = DirectBackend(store, log = {}).use { b ->
        runBlocking {
            b.devices()
            val ch = b.cameraChannel(sn)
            val day = HomeTime.today().format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
            val rows = b.db.stationDay(sn, day, fresh = true).first.mapNotNull { it as? JsonObject }
            val ev = rows.filter { (it["device_sn"] as? JsonPrimitive)?.content == sn }.mapNotNull { (it["storage_path"] as? JsonPrimitive)?.content }.filter { it.contains("/Camera") }.maxOrNull() ?: error("no event today")
            val drive = ev.substringBefore("/Camera")
            println("newest event file: $ev")
            val s = b.controlSession(sn)
            val answer = java.util.concurrent.atomic.AtomicReference<CompletableDeferred<Int>?>(null)
            val got = java.util.concurrent.atomic.AtomicLong(0)
            s.frameListeners += { f ->
                if (f.commandId == Cmd.DOWNLOAD_VIDEO && f.channel == ch) {
                    if (f.dataType == 0 && f.data.size >= 4 && answer.get()?.isCompleted == false) answer.get()?.complete((f.data[0].toInt() and 0xFF) or ((f.data[1].toInt() and 0xFF) shl 8) or ((f.data[2].toInt() and 0xFF) shl 16) or (f.data[3].toInt() shl 24))
                    else got.addAndGet(f.data.size.toLong())
                } else if (f.commandId == Cmd.VIDEO_FRAME || f.commandId == Cmd.AUDIO_FRAME) got.addAndGet(f.raw.size.toLong())
            }
            var misses = 0
            for (line in java.io.File(file).readLines().map { it.trim() }.filter { it.isNotEmpty() && !it.startsWith("#") }) {
                val path = line.replace("{drive}", drive).replace("{ch2}", "%02d".format(ch)).replace("{ch}", ch.toString()).replace("{ym}", day.take(6)).replace("{ymd}", day).replace("{sn}", sn).replace("{ev}", ev)
                val d = CompletableDeferred<Int>(); answer.set(d); got.set(0)
                val t0 = System.nanoTime()
                s.sendStringPair(Cmd.DOWNLOAD_VIDEO, path, s.adminUserId, ch)
                val code = withTimeoutOrNull(2_000) { d.await() }
                val ms = (System.nanoTime() - t0) / 1_000_000
                if (code == -111) { misses++; delay(40); continue }
                if (code == 0) { delay(300); s.sendIntString(Cmd.DOWNLOAD_CANCEL, ch, 0, s.adminUserId, ch) }
                println("  $code in $ms ms${if (code == 0) ", ${got.get()} B in 300 ms" else ""}: ${path.replace(sn, "SN")}")
                if (code == null) { s.sendIntString(Cmd.DOWNLOAD_CANCEL, ch, 0, s.adminUserId, ch) }
                delay(500)
            }
            println("$misses paths answered -111")
        }
    }

    /**
     * `crsweep <sn> <template> <fromBack> <toBack> [step]`: CMD_DOWNLOAD_VIDEO on one path per second from `fromBack` to
     * `toBack` seconds ago (`{s}` = that second as yyyyMMddHHmmss, `{ym}`, `{ymd}`, `{hms}`, `{epoch}`, `{ch2}`), to find
     * folders or files named by a time. An existing path answers 0 (cancelled at once), a missing one -111. Read-only.
     */
    fun sweep(store: dev.eufyfix.core.api.SessionStore, sn: String, template: String, from: Long, to: Long, step: Long) = DirectBackend(store, log = {}).use { b ->
        runBlocking {
            b.devices()
            val ch = b.cameraChannel(sn)
            val s = b.controlSession(sn)
            val answer = java.util.concurrent.atomic.AtomicReference<CompletableDeferred<Int>?>(null)
            s.frameListeners += { f -> if (f.commandId == Cmd.DOWNLOAD_VIDEO && f.channel == ch && f.dataType == 0 && f.data.size >= 4) answer.get()?.complete((f.data[0].toInt() and 0xFF) or ((f.data[1].toInt() and 0xFF) shl 8) or ((f.data[2].toInt() and 0xFF) shl 16) or (f.data[3].toInt() shl 24)) }
            val fmt = java.time.format.DateTimeFormatter.ofPattern("yyyyMMddHHmmss")
            val now = System.currentTimeMillis() / 1000
            val tail = runCatching { b.continuousRanges(sn, now - 3600, now + 600).lastOrNull()?.endSec }.getOrNull()
            println("24/7 saved up to ${tail?.let { now - it }} s ago")
            var missing = 0; var n = 0; var silent = 0
            var sec = (now - from) / step * step
            while (if (from >= to) sec <= now - to else sec >= now - to) {
                val st = java.time.Instant.ofEpochSecond(sec).atZone(HomeTime.zone).format(fmt)
                val su = java.time.Instant.ofEpochSecond(sec).atZone(java.time.ZoneOffset.UTC).format(fmt)
                val path = template.replace("{su}", su).replace("{ymu}", su.take(6)).replace("{ymdu}", su.take(8)).replace("{hu}", su.substring(8, 10)).replace("{hmu}", su.substring(8, 12)).replace("{h}", st.substring(8, 10)).replace("{hm}", st.substring(8, 12)).replace("{d}", st.substring(6, 8)).replace("{s}", st).replace("{ym}", st.take(6)).replace("{ymd}", st.take(8)).replace("{hms}", st.substring(8)).replace("{epoch}", sec.toString()).replace("{ch2}", "%02d".format(ch)).replace("{sn}", sn)
                val d = CompletableDeferred<Int>(); answer.set(d)
                s.sendStringPair(Cmd.DOWNLOAD_VIDEO, path, s.adminUserId, ch)
                val code = withTimeoutOrNull(1_500) { d.await() }
                n++
                if (code == -111) missing++ else {
                    s.sendIntString(Cmd.DOWNLOAD_CANCEL, ch, 0, s.adminUserId, ch)
                    println("  $code: ${path.replace(sn, "SN")} (${now - sec} s ago${tail?.let { ", tail%+d".format(sec - it) } ?: ""})")
                    if (code == null && ++silent >= 3) { println("the HomeBase stopped answering: stopping"); break }
                    delay(300)
                }
                delay(15)
                sec += if (from >= to) step else -step
            }
            println("$n paths: $missing missing")
        }
    }
}
