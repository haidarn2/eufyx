package dev.eufyfix.app.backend

import android.media.MediaExtractor
import android.media.MediaFormat
import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.EufyBackend
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.Picture
import dev.eufyfix.core.api.PtzOp
import dev.eufyfix.core.api.Range
import dev.eufyfix.core.api.RecordedEvent
import dev.eufyfix.core.api.StreamHandle
import dev.eufyfix.core.api.VideoCodec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import java.io.IOException
import java.nio.ByteBuffer
import java.util.concurrent.TimeUnit

/**
 * [EufyBackend] on top of the eufy-fix Node server (its REST API and frames-mode WebSockets). The server
 * listens on 127.0.0.1, so from the Android emulator that's http://10.0.2.2:8080. Kept as a fallback and a
 * yardstick for the native backend.
 */
class ServerBackend(baseUrl: String) : EufyBackend {
    private val base = baseUrl.trimEnd('/')
    private val wsBase = base.replaceFirst("http", "ws")
    private val http = OkHttpClient.Builder()
        .connectTimeout(5, TimeUnit.SECONDS)
        .readTimeout(40, TimeUnit.SECONDS)
        .pingInterval(15, TimeUnit.SECONDS)
        .build()
    private val json = Json { ignoreUnknownKeys = true }

    /** A GET, run and read entirely on the IO dispatcher. */
    private suspend fun <T> get(path: String, read: (Response) -> T): T = withContext(Dispatchers.IO) {
        http.newCall(Request.Builder().url(base + path).build()).execute().use(read)
    }

    private suspend fun getJson(path: String): JsonElement = get(path) { r ->
        val body = r.body.string()
        if (!r.isSuccessful) throw IOException(errorOf(body) ?: "HTTP ${r.code}")
        json.parseToJsonElement(body)
    }

    private suspend fun postJson(path: String, body: JsonObject): JsonElement = withContext(Dispatchers.IO) {
        http.newCall(Request.Builder().url(base + path).post(body.toString().toRequestBody(JSON)).build()).execute().use { r ->
            val text = r.body.string()
            if (!r.isSuccessful) throw IOException(errorOf(text) ?: "HTTP ${r.code}")
            json.parseToJsonElement(text)
        }
    }

    private fun errorOf(body: String) = runCatching { json.parseToJsonElement(body).jsonObject["error"]?.jsonPrimitive?.content }.getOrNull()

    override suspend fun devices(refresh: Boolean): List<Device> =
        getJson("/api/devices").jsonArray.map { e ->
            val o = e.jsonObject
            val caps = o["capabilities"]?.jsonArray?.map { it.jsonPrimitive.content }?.toSet() ?: emptySet()
            val cls = o["deviceClass"]?.jsonPrimitive?.content
            val kind = when {
                o["canLive"]?.jsonPrimitive?.booleanOrNull == true || cls == "camera" -> DeviceKind.CAMERA
                cls == "homebase" -> DeviceKind.HOMEBASE
                "lock" in caps -> DeviceKind.LOCK
                else -> DeviceKind.OTHER
            }
            Device(
                sn = o.str("sn")!!,
                name = o.str("name") ?: o.str("sn")!!,
                model = o.str("model") ?: "",
                kind = kind,
                stationSn = o.str("stationSn"),
                channel = null,
                capabilities = caps,
                props = (o["properties"] as? JsonObject)?.mapValues { (_, v) -> v.primitive() } ?: emptyMap(),
            )
        }

    override fun live(sn: String, sink: MediaSink, audio: Boolean): StreamHandle =
        FrameSocket("$wsBase/ws/live?sn=$sn&mode=frames", sink, playback = false)

    override fun playback(sn: String, beginSec: Long, sink: MediaSink, speed: Int, audio: Boolean): StreamHandle =
        FrameSocket("$wsBase/ws/playback?sn=$sn&t=$beginSec&speed=$speed${if (audio) "&audio=1" else ""}", sink, playback = true)

    override fun eventPlayback(sn: String, eventId: String, sink: MediaSink): StreamHandle {
        val reader = Mp4Reader("$base/api/devices/$sn/events/$eventId/video", sink)
        reader.start()
        return reader
    }

    override suspend fun continuousRanges(sn: String, fromSec: Long, toSec: Long): List<Range> =
        getJson("/api/devices/$sn/continuous?from=$fromSec&to=$toSec").jsonObject["ranges"]!!.jsonArray.map {
            Range(it.jsonObject.long("start")!!, it.jsonObject.long("end")!!)
        }

    override suspend fun events(sn: String, day: String): List<RecordedEvent> =
        getJson("/api/devices/$sn/events?date=${day.replace("-", "")}").jsonObject["events"]!!.jsonArray.map {
            val o = it.jsonObject
            RecordedEvent(
                id = o.str("id")!!, sn = sn, start = o.str("start")!!, end = o.str("end")!!,
                startSec = o.int("startSec") ?: 0, endSec = o.int("endSec") ?: 0,
                types = o["types"]?.jsonArray?.map { t -> t.jsonPrimitive.content } ?: listOf("motion"),
            )
        }

    override suspend fun latestPicture(sn: String): Picture? = picture("/api/devices/$sn/thumb")

    override suspend fun snapshot(sn: String): Picture? = picture("/api/devices/$sn/snapshot?live=1")

    private suspend fun picture(path: String): Picture? = get(path) { r ->
        if (r.isSuccessful) Picture(r.body.bytes(), r.header("x-event-time")) else null
    }

    override suspend fun ptz(sn: String, op: PtzOp) {
        val body = when (op) {
            is PtzOp.Move -> buildJsonObject { put("op", "move"); put("dir", op.direction) }
            is PtzOp.Zoom -> buildJsonObject { put("op", "zoom"); put("value", op.level) }
            is PtzOp.Aim -> buildJsonObject { put("op", "aim"); put("x", op.x); put("y", op.y) }
            is PtzOp.Preview -> buildJsonObject { put("op", "preset"); put("verb", "preview"); put("id", op.preset) }
            PtzOp.Home -> buildJsonObject { put("op", "preset"); put("verb", "preview"); put("id", 0) }
        }
        postJson("/api/devices/$sn/ptz", body)
    }

    override suspend fun setProperty(sn: String, name: String, value: Any) {
        postJson("/api/devices/$sn/control", buildJsonObject {
            put("property", name)
            when (value) {
                is Number -> put("value", value)
                is Boolean -> put("value", value)
                else -> put("value", value.toString())
            }
        })
    }

    override fun close() {
        http.dispatcher.executorService.shutdown()
    }

    // ---- frames-mode socket ----------------------------------------------------------------------

    /**
     * Binary messages: 16-byte header [kind (1 video, 2 audio), flags (bit 0 keyframe), audio codec,
     * 0, u32 source timestamp (BE), f64 wall/recorded ms (BE)] then Annex-B video or an audio frame.
     * Text messages: {type: config|first-frame|flush|ended|error|started}.
     */
    private inner class FrameSocket(url: String, private val sink: MediaSink, private val playback: Boolean) : WebSocketListener(), StreamHandle {
        private var codec = VideoCodec.H264
        private var width = 0
        private var height = 0
        @Volatile private var closed = false
        private val ws: WebSocket = http.newWebSocket(Request.Builder().url(url).build(), this)

        override fun onMessage(webSocket: WebSocket, text: String) {
            val o = runCatching { json.parseToJsonElement(text).jsonObject }.getOrNull() ?: return
            when (o.str("type")) {
                "config" -> {
                    codec = if (o.str("codec")?.contains("265") == true || o.str("codec") == "hevc") VideoCodec.H265 else VideoCodec.H264
                    width = o.int("width") ?: 0
                    height = o.int("height") ?: 0
                }
                "flush" -> sink.onFlush()
                "ended" -> { closed = true; sink.onEnd(null) }
                "error" -> { closed = true; sink.onEnd(IOException(o.str("error") ?: "stream error")) }
            }
        }

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
            if (bytes.size < 16) return
            val b = ByteBuffer.wrap(bytes.toByteArray())
            val kind = b.get(0).toInt()
            val flags = b.get(1).toInt()
            val audioCodec = b.get(2).toInt()
            val srcTs = b.getInt(4).toLong() and 0xFFFFFFFFL
            val wall = b.getDouble(8)
            val data = ByteArray(bytes.size - 16).also { b.position(16); b.get(it) }
            // Live paces on the camera's own clock; playback reports the recorded time (the server paces it).
            val ts = if (playback) wall.toLong() else srcTs
            if (kind == 1) {
                if (flags and 1 != 0 && codec == VideoCodec.H264 && looksHevc(data)) codec = VideoCodec.H265
                sink.onVideo(codec, flags and 1 != 0, ts, width, height, data)
            } else if (kind == 2) {
                val c = when (audioCodec) { 0 -> AudioCodec.AAC_LC; 1 -> AudioCodec.G711A; 2 -> AudioCodec.AAC_ELD; else -> return }
                sink.onAudio(ts, data, c)
            }
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            if (!closed) {
                closed = true
                sink.onEnd(t)
            }
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
            if (!closed) {
                closed = true
                sink.onEnd(null)
            }
        }

        private fun send(o: JsonObject) = ws.send(o.toString())
        override fun seek(timestampMs: Long, hold: Boolean) { send(buildJsonObject { put("type", "seek"); put("t", timestampMs); put("hold", hold) }) }
        override fun setSpeed(speed: Int) { send(buildJsonObject { put("type", "speed"); put("value", speed) }) }
        override fun setAudio(on: Boolean) { send(buildJsonObject { put("type", "audio"); put("on", on) }) }
        override fun pause() { send(buildJsonObject { put("type", "pause") }) }
        override fun resume() { send(buildJsonObject { put("type", "resume") }) }
        override fun close() {
            closed = true
            ws.close(1000, null)
        }
    }

    /** An event recording (MP4 from the server) read with MediaExtractor and handed over at its own pace. */
    private class Mp4Reader(private val url: String, private val sink: MediaSink) : StreamHandle {
        @Volatile private var stopped = false
        @Volatile private var paused = false
        private val thread = Thread(::run, "mp4-reader").apply { isDaemon = true }

        fun start() = thread.start()

        private fun sleep(ms: Long, ns: Int = 0) = Thread.sleep(ms, ns)

        private fun run() {
            val ex = MediaExtractor()
            try {
                ex.setDataSource(url)
                var videoTrack = -1
                var audioTrack = -1
                var codec = VideoCodec.H264
                var w = 0
                var h = 0
                for (i in 0 until ex.trackCount) {
                    val f = ex.getTrackFormat(i)
                    val mime = f.getString(MediaFormat.KEY_MIME) ?: continue
                    if (mime.startsWith("video/") && videoTrack < 0) {
                        videoTrack = i
                        codec = if (mime == MediaFormat.MIMETYPE_VIDEO_HEVC) VideoCodec.H265 else VideoCodec.H264
                        w = f.getInteger(MediaFormat.KEY_WIDTH)
                        h = f.getInteger(MediaFormat.KEY_HEIGHT)
                    } else if (mime == MediaFormat.MIMETYPE_AUDIO_AAC && audioTrack < 0) audioTrack = i
                }
                if (videoTrack < 0) throw IOException("no video in this recording")
                val csd = ex.getTrackFormat(videoTrack).let { f -> (0..2).mapNotNull { f.getByteBuffer("csd-$it") }.fold(ByteArray(0)) { a, b -> a + ByteArray(b.remaining()).also { b.get(it) } } }
                ex.selectTrack(videoTrack)
                val buf = ByteBuffer.allocate(4 * 1024 * 1024)
                val t0 = System.nanoTime()
                var firstUs = -1L
                while (!stopped) {
                    if (paused) { sleep(50); continue }
                    buf.clear()
                    val n = ex.readSampleData(buf, 0)
                    if (n < 0) break
                    val us = ex.sampleTime
                    if (firstUs < 0) firstUs = us
                    // Real time: hand each frame over shortly before it's due.
                    val due = t0 + (us - firstUs) * 1000 - 150_000_000L
                    val wait = due - System.nanoTime()
                    if (wait > 0) sleep(wait / 1_000_000, (wait % 1_000_000).toInt())
                    val key = ex.sampleFlags and MediaExtractor.SAMPLE_FLAG_SYNC != 0
                    val sample = ByteArray(n).also { buf.position(0); buf.get(it, 0, n) }
                    sink.onVideo(codec, key, us / 1000, w, h, if (key) csd + sample else sample)
                    ex.advance()
                }
                if (!stopped) sink.onEnd(null)
            } catch (e: Exception) {
                if (!stopped) sink.onEnd(e)
            } finally {
                ex.release()
            }
        }

        override fun pause() { paused = true }
        override fun resume() { paused = false }
        override fun close() { stopped = true; thread.interrupt() }
    }

    companion object {
        private val JSON = "application/json".toMediaType()

        private fun JsonObject.str(k: String) = (this[k] as? JsonPrimitive)?.takeIf { it.isString || it.content != "null" }?.content
        private fun JsonObject.int(k: String) = (this[k] as? JsonPrimitive)?.intOrNull
        private fun JsonObject.long(k: String) = (this[k] as? JsonPrimitive)?.longOrNull

        private fun JsonElement.primitive(): Any? = when (this) {
            is JsonNull -> null
            is JsonPrimitive -> if (isString) content else booleanOrNull ?: longOrNull ?: doubleOrNull ?: content
            else -> null
        }

        fun looksHevc(au: ByteArray): Boolean {
            val n = minOf(au.size - 4, 64)
            for (i in 0 until n) if (au[i].toInt() == 0 && au[i + 1].toInt() == 0 && au[i + 2].toInt() == 1 && au[i + 3].toInt() == 0x40) return true
            return false
        }
    }
}
