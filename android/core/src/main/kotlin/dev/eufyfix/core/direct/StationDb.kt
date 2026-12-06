package dev.eufyfix.core.direct

import dev.eufyfix.core.api.HomeTime
import dev.eufyfix.core.api.Picture
import dev.eufyfix.core.api.RecordedEvent
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonElement
import java.util.concurrent.ConcurrentHashMap

/**
 * The HomeBase's own database, read over P2P (port of this repo's lib/playback.mjs on the SDK's
 * `readDatabase`/`requestImage`):
 *  - a day's events: `history_record_info` with inner cmd 10011 (the event album query) and
 *    `start_date = end_date = yyyyMMdd`; companion table `record_crop_picture_info` gives `detection_type` bits
 *    (1 face, 2 person, 4 vehicle, 8 pet) per `record_id`;
 *  - each camera's latest event picture: inner cmd 10013 → `{device_sn, payload:{crop_hb3_path}}`, the JPEG then
 *    comes with CMD_DATABASE_IMAGE (1308).
 * The station serves one read at a time; reads are serialised per station.
 */
internal class StationDb(private val backend: DirectBackend) {
    private class Day(val at: Long, val rows: List<JsonElement>, val crops: List<JsonElement>)

    private val dayCache = ConcurrentHashMap<String, Day>()
    private val thumbPaths = ConcurrentHashMap<String, Pair<Long, Map<String, String>>>()
    private val images = object : LinkedHashMap<String, ByteArray>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, ByteArray>?) = size > 40
    }
    private val queues = ConcurrentHashMap<String, Mutex>()
    /**
     * Event pictures take this first, waiting in the caller's coroutine: a row flung past gives up its place (the
     * read itself, once started, still runs to the end in [scope]), and only one picture at a time stands in the
     * station queue, so a clip or a day read asked for meanwhile goes next instead of after every thumbnail.
     */
    private val pictureGates = ConcurrentHashMap<String, Mutex>()

    /**
     * Reads in flight, by what they read. A read runs in our own scope, so a caller that goes away (a day changed
     * quickly, a row scrolled off) doesn't cut it short: an exchange abandoned mid-answer would hand its rows to the
     * next read (the station's answers carry nothing to match them by). Callers asking for the same thing share it.
     */
    private val scope = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.SupervisorJob() + kotlinx.coroutines.Dispatchers.IO)
    private val inflight = ConcurrentHashMap<String, kotlinx.coroutines.Deferred<Any?>>()

    @Suppress("UNCHECKED_CAST")
    internal suspend fun <T> shared(key: String, block: suspend () -> T): T {
        var created: kotlinx.coroutines.Deferred<Any?>? = null
        val d = inflight.computeIfAbsent(key) {
            scope.async(start = kotlinx.coroutines.CoroutineStart.LAZY) { block() }.also { created = it }
        }
        created?.let { c -> c.invokeOnCompletion { inflight.remove(key, c) }; c.start() }
        return d.await() as T
    }

    fun close() = scope.cancel()

    suspend fun <T> queued(stationSn: String, block: suspend () -> T): T {
        val m = queues.getOrPut(stationSn) { Mutex() }
        m.lock()
        try {
            return block()
        } finally {
            m.unlock()
        }
    }

    /** One day's rows for a whole station (`day` = yyyyMMdd); today cached 30 s, other days 10 min. */
    suspend fun stationDay(sn: String, day: String, fresh: Boolean = false): Pair<List<JsonElement>, List<JsonElement>> {
        val stationSn = backend.info(sn).stationSn
        val key = "$stationSn|$day"
        val today = day == HomeTime.today().format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
        val maxAge = if (today) 30_000 else 600_000
        dayCache[key]?.let { if (!fresh && System.currentTimeMillis() - it.at < maxAge) return it.rows to it.crops }
        val d = shared("day|$key|$fresh") { readDay(sn, stationSn, key, day, fresh, maxAge) }
        return d.rows to d.crops
    }

    private suspend fun readDay(sn: String, stationSn: String, key: String, day: String, fresh: Boolean, maxAge: Int): Day {
        val groups = queued(stationSn) {
            // Another read may have filled it while this one waited its turn.
            dayCache[key]?.let { if (!fresh && System.currentTimeMillis() - it.at < maxAge) return@queued null }
            // need_ai 0: without the face tables (person / face feature / re-id rows: ~430 KiB the day list never
            // uses; names come from [people]). res_unzip 0: the answer as a zlib stream (19 KiB instead of 300 for
            // 149 rows). Should the compressed form fail, the second try asks for the plain one.
            read(sn, "history_record_info", ALBUM_QUERY) { attempt -> dayQuery(day, compressed = attempt == 0) }
        } ?: return dayCache.getValue(key)
        fun table(name: String) = groups.firstOrNull { it["table_name"].str == name }?.get("payload").arr ?: emptyList()
        val d = Day(System.currentTimeMillis(), table("history_record_info"), table("record_crop_picture_info"))
        dayCache[key] = d
        // Each entry is a whole station-day of rows: keep the newest dozen reads, not every day ever looked at.
        if (dayCache.size > 12) dayCache.entries.sortedBy { it.value.at }.take(dayCache.size - 12).forEach { dayCache.remove(it.key, it.value) }
        return d
    }

    /**
     * One table read with a timeout that fits how long a read takes (0.25–0.55 s on the LAN) and one more try. The
     * station answers one database read at a time, whoever asks: of two sent together (this app and another client
     * of the same HomeBase) one gets no answer at all, which used to mean waiting out a 30 s timeout.
     */
    internal suspend fun read(sn: String, table: String, innerCmd: Int, query: (attempt: Int) -> Any?): List<JsonElement> {
        var last: Exception? = null
        for (attempt in 0..1) {
            val session = backend.controlSession(sn)
            val timeout = if (session.path == "LAN") READ_TIMEOUT_LAN_MS else READ_TIMEOUT_REMOTE_MS
            try {
                return session.readDatabase(table, innerCmd, query(attempt), timeout)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: IllegalStateException) {
                if (e.message?.contains("refused") == true) throw e
                last = e
                if (attempt == 0) backend.log("[db] $table: no answer in $timeout ms, asking once more")
            }
        }
        throw last ?: IllegalStateException("no answer to the $table read")
    }

    /**
     * The station's face roster (`person_basic_info`, inner cmd 10000 = whole table; SDK `requestFaces`):
     * person id -> name. Auto-named unfamiliar faces ("stranger12") are kept; callers decide how to show them.
     */
    suspend fun people(sn: String): Map<String, String> {
        val stationSn = backend.info(sn).stationSn
        val rows = shared("people|$stationSn") {
            queued(stationSn) {
                read(sn, "person_basic_info", FULL_TABLE) {
                    linkedMapOf(
                        "count" to 2000, "start_date" to "", "end_date" to "", "start_id" to 0, "end_id" to 1, "flag" to 0,
                        "need_ai" to 1, "res_unzip" to 1, "update_time" to "0", "start_time" to "0", "alarm_id" to "",
                    )
                }
            }
        }
        val out = LinkedHashMap<String, String>()
        for (r in rows) {
            val id = r["person_id"]?.toPlain()?.toString() ?: continue
            val name = r["name"].str?.trim()?.takeIf { it.isNotEmpty() } ?: continue
            out[id] = name
        }
        return out
    }

    suspend fun events(sn: String, day: String, fresh: Boolean = false): List<RecordedEvent> {
        val ymd = normalizeDay(day)
        val (rows, crops) = stationDay(sn, ymd, fresh)
        val detected = HashMap<String, Int>()
        val persons = HashMap<String, LinkedHashSet<String>>()
        for (c in crops) {
            val id = c["record_id"]?.let { recordIdOf(it) } ?: continue
            detected.merge(id, c["detection_type"].int ?: 0) { a, b -> a or b }
            personIdOf(c)?.let { persons.getOrPut(id) { LinkedHashSet() } += it }
        }
        return rows.asSequence()
            .filter { r ->
                r["device_sn"].str == sn && PATH_RE.matches(r["storage_path"].str ?: "") &&
                    !r["start_time"].str.isNullOrEmpty() &&
                    (finished(r) || inProgress(r["start_time"].str!!))
            }
            .map { r ->
                val id = recordId(r)
                val start = r["start_time"].str!!
                // Still recording (no end time yet): listed up to now, so it can be played while it's written,
                // as the eufy app does from a notification.
                val end = if (finished(r)) r["end_time"].str!! else HomeTime.now().format(STAMP)
                RecordedEvent(
                    id, sn, start, end, elapsedSec(ymd, start), elapsedEndSec(ymd, start, end), detectionTypes(detected[id] ?: 0),
                    favorite = isFavorite(r), personIds = persons[id]?.toList() ?: emptyList(),
                )
            }
            .distinctBy { it.id }
            .sortedBy { it.start }
            .toList()
    }

    /** The row of one recording (by record id), re-reading the day once if it isn't cached yet. */
    suspend fun recordRow(sn: String, id: String): JsonElement? {
        val day = id.take(8)
        stationDay(sn, day).first.firstOrNull { recordId(it) == id }?.let { return it }
        return stationDay(sn, day, fresh = true).first.firstOrNull { recordId(it) == id }
    }

    suspend fun latestPicture(sn: String): Picture? {
        val stationSn = backend.info(sn).stationSn
        var hit = thumbPaths[stationSn]
        if (hit == null || System.currentTimeMillis() - hit.first > 20_000) {
            hit = shared("thumbs|$stationSn") {
                queued(stationSn) {
                    thumbPaths[stationSn]?.takeIf { System.currentTimeMillis() - it.first <= 20_000 } ?: run {
                        val rows = read(sn, "history_record_info", EVENT_COUNT_QUERY) { emptyMap<String, Any>() }
                        val m = HashMap<String, String>()
                        for (r in rows) {
                            val dsn = r["device_sn"].str ?: continue
                            r["payload"]["crop_hb3_path"].str?.let { m[dsn] = it }
                        }
                        (System.currentTimeMillis() to m).also { thumbPaths[stationSn] = it }
                    }
                }
            }
        }
        val file = hit.second[sn] ?: return null
        if (!THUMB_RE.matches(file)) return null
        val jpeg = synchronized(images) { images[file] } ?: shared("img|$file") { queued(stationSn) { backend.controlSession(sn).requestImage(file) } }.also {
            synchronized(images) { images[file] = it }
        }
        val m = Regex("/(\\d{4})(\\d{2})(\\d{2})(\\d{2})(\\d{2})(\\d{2})/[^/]+$").find(file)
        val at = m?.groupValues?.let { g -> "${g[1]}-${g[2]}-${g[3]} ${g[4]}:${g[5]}:${g[6]}" }
        return Picture(jpeg, at)
    }

    /** Paths the station gave no picture for, and when (not asked again for 10 minutes). */
    private val noPicture = ConcurrentHashMap<String, Long>()

    /**
     * One event's picture: the snapshot in the event's folder on the station's drive (the same kind of file
     * [latestPicture] gets for the newest event), named by a .jpg field of the row if it has one, else
     * `<folder of storage_path>/snapshort.jpg`.
     */
    suspend fun eventPicture(sn: String, id: String): Picture? {
        val row = recordRow(sn, id) ?: return null
        val named = (row as? kotlinx.serialization.json.JsonObject)?.values
            ?.mapNotNull { (it as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { p -> p.isString }?.content }
            ?.firstOrNull { THUMB_RE.matches(it) }
        val video = row["storage_path"].str ?: return null
        val file = named ?: (video.substringBeforeLast('/') + "/snapshort.jpg")
        if (!THUMB_RE.matches(file)) return null
        noPicture[file]?.let { if (System.currentTimeMillis() - it < 600_000) return null }
        val stationSn = backend.info(sn).stationSn
        val jpeg = synchronized(images) { images[file] } ?: try {
            pictureGates.getOrPut(stationSn) { Mutex() }.withLock {
                shared("img|$file") { queued(stationSn) { backend.controlSession(sn).requestImage(file, timeoutMs = 6_000) } }
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            noPicture[file] = System.currentTimeMillis()
            return null
        }.also { synchronized(images) { images[file] = it } }
        return Picture(jpeg, row["start_time"].str)
    }

    companion object {
        const val ALBUM_QUERY = 10011
        const val FULL_TABLE = 10000
        const val EVENT_COUNT_QUERY = 10013
        const val DAY_COUNT = 250
        const val READ_TIMEOUT_LAN_MS = 4_000L
        const val READ_TIMEOUT_REMOTE_MS = 10_000L

        /** The event album query for one day (`yyyyMMdd`); see [readDay] for `need_ai` / `res_unzip`. */
        fun dayQuery(day: String, compressed: Boolean): Map<String, Any?> = linkedMapOf(
            "count" to DAY_COUNT, "start_date" to day, "end_date" to day, "start_id" to 0, "end_id" to 1, "flag" to 0,
            "need_ai" to 0, "res_unzip" to (if (compressed) 0 else 1), "update_time" to "0", "start_time" to "0", "alarm_id" to "",
        )
        val PATH_RE = Regex("^/zx/[a-z0-9_]+/Camera\\d+/\\d{6}/\\d{14}/\\d{14}\\.zxvideo$")
        val THUMB_RE = Regex("^/zx/[a-z0-9_]+/Camera\\d+/\\d{6}/\\d{14}/[A-Za-z0-9_]+\\.jpg$")

        fun recordId(r: JsonElement): String = r["record_id"]?.let { recordIdOf(it) } ?: ""

        /** A record id as text (a JSON number, possibly read as a double). */
        fun recordIdOf(v: JsonElement): String? = v.toPlain()?.let { if (it is Double) it.toLong().toString() else it.toString() }

        /** The row's favourite flag (`has_lock`: 1 = marked). */
        fun isFavorite(r: JsonElement): Boolean = r["has_lock"].long == 1L

        /** A crop's recognised person (`person_id` > 0), as text. */
        fun personIdOf(c: JsonElement): String? = c["person_id"].long?.takeIf { it > 0 }?.toString()

        /** "yyyy-MM-dd" or "yyyyMMdd" → "yyyyMMdd". */
        fun normalizeDay(day: String): String {
            val d = day.replace("-", "")
            require(Regex("^\\d{8}$").matches(d)) { "day must be yyyy-MM-dd" }
            return d
        }

        private val STAMP = java.time.format.DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss")

        private fun finished(r: JsonElement) = (r["end_time"].str ?: "").let { it.isNotEmpty() && !it.startsWith("0000") }

        /** A row without an end time that started in the last 10 minutes: a recording under way (older ones never finished). */
        private fun inProgress(start: String): Boolean = runCatching {
            val t = java.time.LocalDateTime.parse(start.trim().replace('T', ' ').take(19), STAMP)
            val age = java.time.Duration.between(t, HomeTime.now()).seconds
            age in -60..600
        }.getOrDefault(false)

        /** The end in seconds of the START's day: past midnight it runs over 86400 (never before the start). */
        fun endSec(start: String, end: String): Int {
            val s = secOfDay(start)
            var e = secOfDay(end)
            val days = runCatching {
                java.time.temporal.ChronoUnit.DAYS.between(java.time.LocalDate.parse(start.trim().take(10)), java.time.LocalDate.parse(end.trim().take(10)))
            }.getOrDefault(0L)
            e += (days * 86_400).toInt()
            return maxOf(e, s)
        }

        /**
         * Seconds from the house's midnight starting `ymd` to the house wall-clock time `stamp`, i.e. on the same
         * scale as the 24/7 ranges (epoch − midnight). The same as [secOfDay] except on a daylight-saving change day,
         * where the hour after the change is an hour off on the wall clock.
         */
        fun elapsedSec(ymd: String, stamp: String): Int = runCatching {
            val day = java.time.LocalDate.parse(ymd, java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
            val t = java.time.LocalDateTime.parse(stamp.trim().replace('T', ' ').take(19), STAMP)
            (HomeTime.epoch(t) - HomeTime.dayStart(day)).toInt()
        }.getOrElse { secOfDay(stamp) }

        /** [endSec] on the [elapsedSec] scale (never before the start). */
        fun elapsedEndSec(ymd: String, start: String, end: String): Int {
            val s = elapsedSec(ymd, start)
            val e = runCatching {
                java.time.LocalDateTime.parse(end.trim().replace('T', ' ').take(19), STAMP)
                elapsedSec(ymd, end)
            }.getOrElse { s + (endSec(start, end) - secOfDay(start)) }
            return maxOf(e, s)
        }

        fun secOfDay(s: String): Int {
            val m = Regex("(\\d{2}):(\\d{2}):(\\d{2})$").find(s) ?: return 0
            return m.groupValues[1].toInt() * 3600 + m.groupValues[2].toInt() * 60 + m.groupValues[3].toInt()
        }

        /** detection bits → ["person", "vehicle", "pet"]; nothing recognised → ["motion"]. */
        fun detectionTypes(bits: Int): List<String> {
            val out = ArrayList<String>()
            if (bits and (1 or 2) != 0) out += "person"
            if (bits and 4 != 0) out += "vehicle"
            if (bits and 8 != 0) out += "pet"
            return out.ifEmpty { listOf("motion") }
        }
    }
}
