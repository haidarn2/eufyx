package dev.eufyfix.core.tools

import dev.eufyfix.core.api.SessionStore
import dev.eufyfix.core.direct.DirectBackend
import kotlinx.coroutines.runBlocking

/**
 * Read-only checks for the lock, favourite and faces work (`core research devices …`). Prints counts, shapes and
 * modes only: no names, no pictures written, serials shortened. Never sends a lock/unlock, a settings write, a
 * favourite or a delete.
 *
 *   lockgw <lockSn>          connect to a lock (its own station) and report how it seals commands; nothing sent
 *   autolock <lockSn>        read the lock's auto-lock setting (the ff09 settings GET)
 *   faces <anySn>            the HomeBase's face roster: counts, picture path shapes, one picture's size
 *   evflags <camSn> <day>    a day's events: how many are favourites, how many carry a recognised person
 */
object DevicesProbe {
    private fun short(sn: String) = "…" + sn.takeLast(4)
    private fun mask(path: String) = path.replace(Regex("[0-9]"), "d").replace(Regex("(?<=/)[A-Za-z]{12,}(?=[/.])"), "<id>")

    fun run(args: List<String>, store: SessionStore) {
        val b = DirectBackend(store, log = { if (System.getenv("EUFY_VERBOSE") != null) System.err.println(it) })
        try {
            runBlocking {
                b.devices()
                when (args.firstOrNull()) {
                    "lockgw" -> {
                        val sn = args[1]
                        val addr = b.stationAddr(sn)
                        val t = System.currentTimeMillis()
                        val s = b.stations.newSession(addr, "${sn.takeLast(4)}/probe").start()
                        try {
                            s.awaitConnected()
                            val l2 = s.awaitLevel2(10_000)
                            println("lock ${short(sn)}: connected via ${s.path} in ${System.currentTimeMillis() - t} ms; level2=$l2 rsaKey=${s.hasLevel2EcbKey} refused=${s.gatewayRefused} cipher=${s.gatewayCipherId}")
                        } finally {
                            s.close("probe done")
                        }
                    }
                    "autolock" -> {
                        val sn = args[1]
                        val t = System.currentTimeMillis()
                        val a = b.autoLock(sn)
                        println("lock ${short(sn)}: auto-lock ${if (a.enabled) "on" else "off"}, delay ${a.delaySeconds} s (${System.currentTimeMillis() - t} ms)")
                    }
                    "faces" -> {
                        val sn = args[1]
                        val t = System.currentTimeMillis()
                        val people = b.faces(sn)
                        println("${people.size} people in ${System.currentTimeMillis() - t} ms: ${people.count { !it.stranger }} named, ${people.count { it.stranger }} strangers, ${people.sumOf { it.faces }} faces, ${people.count { it.lastSeen != null }} with a time")
                        val withFaces = people.filter { it.faces > 0 }
                        println("with a face picture listed: ${withFaces.size}")
                        val first = withFaces.firstOrNull { it.stranger } ?: withFaces.firstOrNull()
                        if (first != null) {
                            val t2 = System.currentTimeMillis()
                            val pic = b.facePicture(sn, first.id)
                            println("one picture (${if (first.stranger) "a stranger" else "a named person"}): ${pic?.jpeg?.size ?: "none"} B, jpeg=${pic?.jpeg?.let { it.size > 2 && it[0] == 0xFF.toByte() && it[1] == 0xD8.toByte() }} in ${System.currentTimeMillis() - t2} ms")
                        }
                    }
                    "facepaths" -> {
                        // The shapes of the face picture paths (digits masked), to check the path filter.
                        val sn = args[1]
                        val day = dev.eufyfix.core.api.HomeTime.today().format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)
                        val groups = b.db.read(sn, "history_record_info", dev.eufyfix.core.direct.StationDb.ALBUM_QUERY) {
                            linkedMapOf("count" to 1, "start_date" to day, "end_date" to day, "start_id" to 0, "end_id" to 1, "flag" to 0,
                                "need_ai" to 1, "res_unzip" to 0, "update_time" to "0", "start_time" to "0", "alarm_id" to "")
                        }
                        val faces = groups.firstOrNull { (it as? kotlinx.serialization.json.JsonObject)?.get("table_name")?.toString()?.trim('"') == "face_feature_info" }
                            ?.let { (it as kotlinx.serialization.json.JsonObject)["payload"] as? kotlinx.serialization.json.JsonArray } ?: kotlinx.serialization.json.JsonArray(emptyList())
                        val paths = faces.mapNotNull { (it as? kotlinx.serialization.json.JsonObject)?.get("face_picture_content")?.let { p -> (p as? kotlinx.serialization.json.JsonPrimitive)?.content } }
                        println("${groups.size} tables, ${faces.size} face rows, ${paths.size} paths, ${paths.count { dev.eufyfix.core.direct.Faces.pictureFileOk(it) }} accepted by the filter")
                        paths.map { mask(it) }.groupingBy { it }.eachCount().entries.sortedByDescending { it.value }.take(6).forEach { println("  ${it.value}x ${it.key}") }
                    }
                    "evflags" -> {
                        val sn = args[1]
                        val ev = b.events(sn, args[2], fresh = true)
                        println("${ev.size} events: ${ev.count { it.favorite }} favourites, ${ev.count { it.personIds.isNotEmpty() }} with a recognised person (${ev.flatMap { it.personIds }.toSet().size} distinct)")
                    }
                    else -> println("devices: lockgw <lockSn> | autolock <lockSn> | faces <sn> | evflags <camSn> <yyyy-MM-dd>")
                }
            }
        } finally {
            b.close()
        }
    }
}
