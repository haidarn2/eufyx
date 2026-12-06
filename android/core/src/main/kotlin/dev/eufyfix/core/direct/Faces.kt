package dev.eufyfix.core.direct

import dev.eufyfix.core.api.HomeTime
import dev.eufyfix.core.api.Person
import dev.eufyfix.core.api.Picture
import kotlinx.serialization.json.JsonElement
import java.util.concurrent.ConcurrentHashMap

/**
 * The HomeBase's face roster, read-only: `person_basic_info` (one row per person: `person_id`, `name`, …; the
 * unfamiliar ones are auto-named "StrangerN") and `face_feature_info` (the face pictures it keeps per person:
 * `person_id`, `face_picture_content` = the picture's file on the station, `create_time`, `update_time`).
 *
 * Both tables come with the event album query when it asks for the AI tables (`need_ai: 1`): whole tables, whatever
 * the day (measured: 50 people, 300 faces). One read, cached; pictures through CMD_DATABASE_IMAGE (1308) like the
 * event pictures, kept in memory only.
 */
internal class Faces(private val b: DirectBackend) {
    private class Roster(val at: Long, val people: List<Person>, val pictures: Map<String, String>)

    private val rosters = ConcurrentHashMap<String, Roster>()
    private val images = object : LinkedHashMap<String, ByteArray>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, ByteArray>?) = size > 60
    }
    private val noPicture = ConcurrentHashMap<String, Long>()

    suspend fun list(sn: String, fresh: Boolean = false): List<Person> = roster(sn, fresh).people

    private suspend fun roster(sn: String, fresh: Boolean): Roster {
        val stationSn = b.info(sn).stationSn
        rosters[stationSn]?.let { if (!fresh && System.currentTimeMillis() - it.at < MAX_AGE_MS) return it }
        val groups = b.db.shared("faces|$stationSn|$fresh") {
            b.db.queued(stationSn) {
                b.db.read(sn, "history_record_info", StationDb.ALBUM_QUERY) { attempt -> query(attempt == 0) }
            }
        }
        fun table(name: String) = groups.firstOrNull { it["table_name"].str == name }?.get("payload").arr ?: emptyList()
        return build(table("person_basic_info"), table("face_feature_info")).also { rosters[stationSn] = it }
    }

    private fun query(compressed: Boolean): Map<String, Any?> {
        val day = HomeTime.today().format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
        return linkedMapOf(
            "count" to 1, "start_date" to day, "end_date" to day, "start_id" to 0, "end_id" to 1, "flag" to 0,
            "need_ai" to 1, "res_unzip" to (if (compressed) 0 else 1), "update_time" to "0", "start_time" to "0", "alarm_id" to "",
        )
    }

    private fun build(persons: List<JsonElement>, faces: List<JsonElement>): Roster = Roster(System.currentTimeMillis(), people(persons, faces), pictures(faces))

    suspend fun picture(sn: String, personId: String): Picture? {
        val stationSn = b.info(sn).stationSn
        val file = roster(sn, false).pictures[personId] ?: return null
        if (!pictureFileOk(file)) return null
        noPicture[file]?.let { if (System.currentTimeMillis() - it < 600_000) return null }
        val jpeg = synchronized(images) { images[file] } ?: try {
            b.db.shared("face|$file") { b.db.queued(stationSn) { b.controlSession(sn).requestImage(file, timeoutMs = 6_000) } }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            noPicture[file] = System.currentTimeMillis()
            return null
        }.also { synchronized(images) { images[file] = it } }
        return Picture(jpeg, null)
    }

    companion object {
        const val MAX_AGE_MS = 10 * 60_000L
        private val STRANGER = Regex("^stranger\\s*\\d*$", RegexOption.IGNORE_CASE)

        fun isStranger(name: String?): Boolean = name.isNullOrBlank() || STRANGER.matches(name.trim())

        private fun id(e: JsonElement?): String? = e.long?.takeIf { it > 0 }?.toString()

        private fun stamp(r: JsonElement, vararg keys: String): String? =
            keys.mapNotNull { k -> r[k].str?.trim()?.takeIf { it.length >= 19 && !it.startsWith("0000") }?.take(19) }.maxOrNull()

        private val NAME_STAMP = Regex("""/(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})_[^/]*$""")

        /**
         * When a face picture was taken: the time its file name starts with (`…/facepic/<n>/yyyyMMddHHmmss_…jpg`), else
         * the row's `create_time`.
         */
        fun takenAt(f: JsonElement): String? {
            val m = f["face_picture_content"].str?.let { NAME_STAMP.find(it) }
            if (m != null) {
                val g = m.groupValues
                if (g[1].toInt() in 2000..2100 && g[2].toInt() in 1..12 && g[3].toInt() in 1..31) return "${g[1]}-${g[2]}-${g[3]} ${g[4]}:${g[5]}:${g[6]}"
            }
            return stamp(f, "create_time")
        }

        /** Named people first (by name), then strangers, newest first. */
        fun people(persons: List<JsonElement>, faces: List<JsonElement>): List<Person> {
            val byPerson = faces.groupBy { id(it["person_id"]) }
            val out = ArrayList<Person>()
            for (r in persons) {
                val pid = id(r["person_id"]) ?: continue
                val name = r["name"].str?.trim()?.takeIf { it.isNotEmpty() }
                val mine = byPerson[pid].orEmpty()
                val taken = mine.mapNotNull { takenAt(it) }.distinct().sortedDescending()
                val seen = (taken + mine.mapNotNull { stamp(it, "create_time", "update_time") } + listOfNotNull(stamp(r, "update_time"))).maxOrNull()
                out += Person(pid, name, isStranger(name), seen, mine.size, taken)
            }
            return out.distinctBy { it.id }.sortedWith(
                compareBy<Person> { it.stranger }
                    .thenComparator { a, c -> if (!a.stranger) (a.name ?: "").compareTo(c.name ?: "", ignoreCase = true) else (c.lastSeen ?: "").compareTo(a.lastSeen ?: "") },
            )
        }

        /** Each person's newest face picture file. */
        fun pictures(faces: List<JsonElement>): Map<String, String> {
            val best = HashMap<String, Pair<String, String>>()
            for (f in faces) {
                val pid = id(f["person_id"]) ?: continue
                val file = f["face_picture_content"].str?.trim()?.takeIf { pictureFileOk(it) } ?: continue
                val at = stamp(f, "create_time", "update_time") ?: ""
                val cur = best[pid]
                if (cur == null || at > cur.second) best[pid] = file to at
            }
            return best.mapValues { it.value.first }
        }

        /** A plain absolute picture path on the station (what CMD_DATABASE_IMAGE is asked for; nothing else). */
        fun pictureFileOk(f: String): Boolean = f.length in 6..300 && !f.contains("..") && FILE_RE.matches(f)

        private val FILE_RE = Regex("^/[A-Za-z0-9_./\\-]+\\.(jpg|jpeg|png|bmp)$", RegexOption.IGNORE_CASE)
    }
}
