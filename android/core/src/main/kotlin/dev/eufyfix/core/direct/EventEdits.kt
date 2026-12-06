package dev.eufyfix.core.direct

import dev.eufyfix.core.api.DeleteResult
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/**
 * Event favourites and deletes on the HomeBase's event database, as eufy's HomeBase 3 script sends them:
 *  - favourite (`EventVideoToFavoritesParser`): CMD_DATABASE (1306) with inner cmd 10002 (PLAYBACK_COLLECTION),
 *    `payload: [{data: [{field: "has_lock", val: "1" | "0"}], id: <record_id>}]`. It rides the same path as the
 *    database reads. The row's `has_lock` is the flag the event list shows.
 *  - delete (`HbDeleteEventParser`): SET_PAYLOAD (1350) with cmd 10001 (APP_CMD_EVNETS_DELETE) and
 *    `payload: {payload: [...], table: "history_record_info"}`. The script passes the app's list straight through, so
 *    the entries' shape is not known from it: each entry here names the row both ways, `{id, record_id}` (the row's
 *    only key is `record_id`; the favourite command calls the same value `id`). Unverified on hardware.
 * After either, the day is read again from the station and the result is what the station then lists.
 * 24/7 footage is never deleted here.
 */
internal object EventEdits {
    const val INNER_COLLECTION = 10002
    const val CMD_EVENTS_DELETE = 10001
    const val TABLE = "history_record_info"
    /** Most ids sent in one delete. */
    const val MAX_DELETE = 50

    fun favoriteInner(recordId: Long, favorite: Boolean, transaction: String): Map<String, Any?> = linkedMapOf(
        "cmd" to INNER_COLLECTION,
        "payload" to listOf(linkedMapOf(
            "data" to listOf(linkedMapOf("field" to "has_lock", "val" to if (favorite) "1" else "0")),
            "id" to recordId,
        )),
        "transaction" to transaction,
    )

    fun favoriteEnvelope(accountId: String, recordId: Long, favorite: Boolean, transaction: String): String = jsonString(linkedMapOf(
        "account_id" to accountId, "cmd" to Cmd.DATABASE, "mChannel" to 255, "mValue3" to 0,
        "payload" to favoriteInner(recordId, favorite, transaction),
    ))

    fun deletePayload(recordIds: List<Long>): Map<String, Any?> {
        require(recordIds.isNotEmpty()) { "nothing to delete" } // never an empty list: what the station does with one is unknown
        require(recordIds.size <= MAX_DELETE) { "at most $MAX_DELETE at a time" }
        require(recordIds.all { it > 0 }) { "bad record id" }
        return linkedMapOf(
            "payload" to recordIds.map { linkedMapOf("id" to it, "record_id" to it) },
            "table" to TABLE,
        )
    }

    /** The result code in a database / notify answer (`mIntRet`, `ret`, `code`), if it has one. */
    fun answerCode(j: JsonElement?): Int? {
        if (j !is JsonObject) return null
        for (k in listOf("mIntRet", "ret", "code", "result")) j[k].int?.let { return it }
        (j["payload"] as? JsonObject)?.let { p -> for (k in listOf("mIntRet", "ret", "code", "result")) p[k].int?.let { return it } }
        return null
    }

    private fun recordIdNumber(id: String): Long = id.toLongOrNull()?.takeIf { it > 0 } ?: throw IllegalArgumentException("bad event id")

    suspend fun setFavorite(b: DirectBackend, sn: String, id: String, favorite: Boolean) {
        val rid = recordIdNumber(id)
        val row = b.db.recordRow(sn, id) ?: throw IllegalStateException("the HomeBase doesn't list that event")
        require(row["device_sn"].str == sn) { "that event belongs to another camera" }
        val stationSn = b.info(sn).stationSn
        val code = b.db.queued(stationSn) {
            val s = b.controlSession(sn)
            val transaction = System.currentTimeMillis().toString()
            val done = CompletableDeferred<Int>()
            val l: (P2PFrame) -> Unit = { f ->
                val j = f.json
                if ((f.commandId == Cmd.DATABASE || f.commandId == Cmd.NOTIFY_PAYLOAD) && j != null &&
                    (j["transaction"].str == transaction || j["cmd"].int == INNER_COLLECTION)
                ) answerCode(j)?.let { done.complete(it) }
            }
            s.frameListeners += l
            try {
                s.sendDatabase(favoriteEnvelope(s.adminUserId, rid, favorite, transaction), 255)
                withTimeoutOrNull(6_000) { done.await() }
            } finally {
                s.frameListeners -= l
            }
        }
        b.log("[events ${sn.takeLast(4)}] favourite ${if (favorite) "on" else "off"}: answer ${code ?: "none"}")
        if (code != null && code != 0) throw CommandRefusedException("the HomeBase refused it (code $code)", code)
        // What the station lists now is the answer.
        val day = row["start_time"].str?.take(10)?.replace("-", "") ?: id.take(8)
        val now = b.db.stationDay(sn, day, fresh = true).first.firstOrNull { StationDb.recordId(it) == id }
        if (now != null && StationDb.isFavorite(now) != favorite) throw IllegalStateException("the HomeBase didn't change it")
    }

    suspend fun delete(b: DirectBackend, sn: String, ids: List<String>): DeleteResult {
        val wanted = ids.distinct()
        require(wanted.isNotEmpty()) { "nothing to delete" }
        require(wanted.size <= MAX_DELETE) { "at most $MAX_DELETE at a time" }
        // Only rows the station lists for this camera, and the days they're on (to read again afterwards).
        val days = LinkedHashMap<String, String>()
        for (id in wanted) {
            recordIdNumber(id)
            val row = b.db.recordRow(sn, id) ?: continue
            if (row["device_sn"].str != sn) continue
            days[id] = row["start_time"].str?.take(10)?.replace("-", "") ?: id.take(8)
        }
        if (days.isEmpty()) return DeleteResult(emptyList(), emptyList(), null)
        val stationSn = b.info(sn).stationSn
        val code = b.db.queued(stationSn) {
            val s = b.controlSession(sn)
            if (!s.hasLevel2Key && !s.awaitLevel2(8_000)) throw IllegalStateException("the HomeBase session isn't ready (no level-2 key)")
            val done = CompletableDeferred<Int>()
            val l: (P2PFrame) -> Unit = { f ->
                if (f.commandId == Cmd.SET_PAYLOAD && f.channel == 255) s.resultCode(f)?.let { done.complete(it) }
                val j = f.json
                if (j != null && j["cmd"].int == CMD_EVENTS_DELETE) answerCode(j)?.let { done.complete(it) }
            }
            s.frameListeners += l
            try {
                if (!s.sendControlLevel2(CMD_EVENTS_DELETE, 255, deletePayload(days.keys.map { it.toLong() }), mValue3 = 0)) {
                    throw IllegalStateException("not connected to the HomeBase")
                }
                withTimeoutOrNull(10_000) { done.await() }
            } finally {
                s.frameListeners -= l
            }
        }
        b.log("[events ${sn.takeLast(4)}] delete ${days.size}: answer ${code ?: "none"}")
        val listed = HashSet<String>()
        for (day in days.values.toSet()) {
            for (r in b.db.stationDay(sn, day, fresh = true).first) listed += StationDb.recordId(r)
        }
        val remaining = days.keys.filter { it in listed }
        return DeleteResult(days.keys.filter { it !in listed }, remaining, code)
    }
}
