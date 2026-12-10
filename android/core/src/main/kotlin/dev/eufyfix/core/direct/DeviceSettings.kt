package dev.eufyfix.core.direct

import dev.eufyfix.core.api.ActivityZones
import dev.eufyfix.core.api.CameraSettings
import dev.eufyfix.core.api.ZoneList
import dev.eufyfix.core.api.Snooze
import dev.eufyfix.core.direct.DeviceSpecs.Ctx
import dev.eufyfix.core.direct.DeviceSpecs.Plan
import dev.eufyfix.core.direct.DeviceSpecs.Wire
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull

/**
 * The camera page's settings, notification switches, snooze and the S4's Wi-Fi signal test (research/eufy-app-features.md
 * 2.4, 3.6, 3.7; probes-2.md Q8, Q9). What each model offers and how it's written is in [DeviceSpecs].
 *
 * Values are read from the HomeBase's param table ([StationTable], pushed on every session), over eufy's cloud copy
 * of the device's params. A write sends the plugin's frame, waits for the station's answer, and notes the new value
 * in the held table; the backend then uploads the plugin's `update` param to the cloud (when `storeSettingsInCloud`
 * is on), like the night vision write. A frame the station doesn't answer counts as done only when a fresh table
 * from the station shows the new value.
 */
internal object DeviceSettings {
    // ---- reading ---------------------------------------------------------------------------------------------------

    /** The table for [sn]'s station, waiting (up to [waitMs]) for one when none came yet; `fresh` asks for a new one. */
    private suspend fun table(b: DirectBackend, sn: String, fresh: Boolean, waitMs: Long = 6_000): StationTable? {
        val st = b.info(sn).stationSn
        val tables = b.stations.tables
        if (!fresh) tables[st]?.let { return it }
        val next = tables.next(st)
        try {
            val s = b.controlSession(sn)
            if (!s.hasLevel2Key) s.awaitLevel2(8_000)
            if (!fresh) tables[st]?.let { return it }
            // The SDK's own table query (read-only), as sent once at every session start.
            else s.sendRawLevel2(P2PSession.STATION_TABLE_QUERY, 0, Cmd.CAMERA_INFO)
            return withTimeoutOrNull(waitMs) { next.await() } ?: tables[st]
        } finally {
            next.cancel()
        }
    }

    /** The camera's current params: the station table's entries for its channel over the cloud copy. */
    private suspend fun params(b: DirectBackend, sn: String, fresh: Boolean): Pair<Map<Int, String>, Boolean> {
        val i = b.info(sn)
        val t = try {
            if (i.attached && i.channel != null) table(b, sn, fresh) else null
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            b.log("[settings ${sn.takeLast(4)}] no station table: ${e.message}")
            null
        }
        val own = i.channel?.let { t?.of(it) }.orEmpty()
        return (i.params + own) to own.isNotEmpty()
    }

    suspend fun read(b: DirectBackend, sn: String, fresh: Boolean): CameraSettings? {
        val i = b.info(sn)
        if (DeviceSpecs.family(i.model) == null || !i.attached) return null
        val (params, fromStation) = params(b, sn, fresh)
        return CameraSettings(
            settings = DeviceSpecs.settings(i.model, params),
            snooze = DeviceSpecs.snoozeOf(params[DeviceSpecs.SNOOZE], System.currentTimeMillis() / 1000),
            canSnooze = DeviceSpecs.canSnooze(i.model),
            signalTest = DeviceSpecs.family(i.model) == DeviceSpecs.S4,
            fromStation = fromStation,
        )
    }

    // ---- writing ---------------------------------------------------------------------------------------------------

    private suspend fun ctx(b: DirectBackend, sn: String): Ctx {
        // The current params too: a write that rewrites a stored JSON (the S4's 2730) keeps the rest of it.
        val params = runCatching { params(b, sn, fresh = false).first }.getOrDefault(emptyMap())
        return Ctx(b.info(sn).model, b.cameraChannel(sn), System.currentTimeMillis() / 1000, params, b.info(sn).adminUserId)
    }

    /** The result code in a station's answer frame: 4 bytes, or padded to 132 (as for 1035 / 1350 / 1700). */
    private fun code(f: P2PFrame): Int? = if (f.json == null && (f.data.size == 4 || f.data.size == 132)) f.data.i32le(0) else null

    /**
     * Send one frame and wait for the station's result for (command, channel): 0 = done; one retry on codes 1–20 (SDK
     * `WRITE_ANSWER`). Null: no answer within [timeoutMs].
     */
    private suspend fun answered(s: P2PSession, commandId: Int, channel: Int, timeoutMs: Long, send: () -> Boolean): Int? {
        for (attempt in 0..1) {
            val result = CompletableDeferred<Int>()
            val l: (P2PFrame) -> Unit = { f -> if (f.commandId == commandId && f.channel == channel) code(f)?.let { result.complete(it) } }
            s.frameListeners += l
            try {
                if (!send()) throw IllegalStateException("command $commandId not sent (the HomeBase session isn't ready)")
                val c = withTimeoutOrNull(timeoutMs) { result.await() } ?: return null
                if (c == 0) return 0
                if (attempt == 0 && c in 1..20) continue
                return c
            } finally {
                s.frameListeners -= l
            }
        }
        return null
    }

    /** Send a planned write, frame by frame; then note it in the held table. */
    private suspend fun run(b: DirectBackend, sn: String, plan: Plan, what: String) {
        val s = b.controlSession(sn)
        if (!s.hasLevel2Key && !s.awaitLevel2(8_000)) throw IllegalStateException("the HomeBase session isn't ready (no level-2 key)")
        val i = b.info(sn)
        for (w in plan.wires) {
            val code = when (w) {
                is Wire.Payload -> answered(s, Cmd.SET_PAYLOAD, w.channel, 10_000) { s.sendControlLevel2(w.cmd, w.channel, w.payload, w.mValue3) }
                is Wire.Control -> {
                    val json = jsonString(linkedMapOf("commandType" to w.commandType, "data" to w.data))
                    answered(s, Cmd.CONTROL_PAYLOAD, w.channel, 10_000) { s.sendRawLevel2(json.toByteArray(), w.channel, Cmd.CONTROL_PAYLOAD) }
                }
                is Wire.Direct -> answered(s, w.cmd, w.channel, 10_000) { s.sendRawLevel2(P2PWire.directBinaryBody(w.value, s.adminUserId, w.channel), w.channel, w.cmd) }
                is Wire.Json -> {
                    val json = jsonString(LinkedHashMap<String, Any?>().apply { put(w.accountKey, s.adminUserId); putAll(w.fields) })
                    answered(s, w.cmd, w.channel, 8_000) { s.sendRawLevel2(json.toByteArray(), w.channel, w.cmd) }
                }
            }
            when {
                code == 0 -> {}
                code != null -> throw CommandRefusedException("the HomeBase refused it (code $code)", code)
                // No answer: done only if the station's own table now shows the value.
                !confirmedByTable(b, sn, plan) -> throw CommandRefusedException("the HomeBase didn't confirm it (the camera may be asleep or out of reach)", null)
            }
        }
        i.channel?.let { ch -> for ((id, v) in plan.table) b.stations.tables.update(i.stationSn, ch, id, v) }
        b.log("[settings ${sn.takeLast(4)}] $what confirmed by the station")
    }

    /** Ask the station for its table again and check the values [plan] changes (1271 by whether a snooze is on). */
    private suspend fun confirmedByTable(b: DirectBackend, sn: String, plan: Plan): Boolean {
        if (plan.table.isEmpty()) return false
        val ch = b.info(sn).channel ?: return false
        val t = runCatching { table(b, sn, fresh = true) }.getOrNull()?.of(ch) ?: return false
        plan.check?.let { return it(t) }
        val now = System.currentTimeMillis() / 1000
        return plan.table.all { (id, want) ->
            val got = t[id]
            if (id == DeviceSpecs.SNOOZE) (DeviceSpecs.snoozeOf(got, now) != null) == (DeviceSpecs.snoozeOf(want, now) != null)
            else got?.trim() == want
        }
    }

    suspend fun set(b: DirectBackend, sn: String, key: String, value: Int): Plan {
        val plan = DeviceSpecs.plan(key, value, ctx(b, sn))
        run(b, sn, plan, key)
        return plan
    }

    suspend fun snooze(b: DirectBackend, sn: String, minutes: Int): Pair<Plan, Snooze?> {
        val c = ctx(b, sn)
        if (!DeviceSpecs.canSnooze(c.model)) throw UnsupportedOperationException("this camera can't be snoozed from here")
        val plan = DeviceSpecs.snoozePlan(c, minutes)
        run(b, sn, plan, if (minutes > 0) "snooze $minutes min" else "snooze cancelled")
        return plan to (if (minutes > 0) Snooze(c.nowSec, minutes) else null)
    }

    // ---- activity zones ([ZoneSpecs]) --------------------------------------------------------------------------

    suspend fun zones(b: DirectBackend, sn: String, fresh: Boolean): ActivityZones? {
        val i = b.info(sn)
        if (ZoneSpecs.limits(i.model) == null || !i.attached) return null
        val (params, fromStation) = params(b, sn, fresh)
        return ZoneSpecs.read(i.model, params, fromStation)
    }

    suspend fun setZones(b: DirectBackend, sn: String, list: ZoneList): Plan {
        // Read the table fresh: another app may have changed the zones, and the S4's cloud upload carries its other
        // lens and positions as held. Those are only in the station's table (not the cloud copy), so an S4 write waits
        // for it.
        val fromStation = params(b, sn, fresh = true).second
        if (ZoneSpecs.limits(b.info(sn).model)?.perPosition == true && !fromStation) throw IllegalStateException("the HomeBase's own table hasn't arrived yet, so the S4's other lens can't be kept; try again in a moment")
        val plan = ZoneSpecs.plan(ctx(b, sn), list)
        run(b, sn, plan, "activity zones (lens ${list.lens}${list.position?.let { ", position $it" } ?: ""}, ${list.zones.size} zones)")
        return plan
    }

    // ---- Wi-Fi signal test (S4, read-only) ---------------------------------------------------------------------

    const val WIFI_SIGNAL = 1405

    /**
     * A bare 1405 on the camera's channel (the plugin's v1); the camera answers `1351 {cmd:1405, payload:{value: dBm}}`
     * at once (possibly a cached value), then again ~11 s later with the measurement (probes-2.md Q8). Returns the
     * second answer, or the first when no second comes within 16 s.
     */
    suspend fun signalTest(b: DirectBackend, sn: String, first: (Int) -> Unit): Int {
        val i = b.info(sn)
        if (DeviceSpecs.family(i.model) != DeviceSpecs.S4) throw UnsupportedOperationException("the signal test is offered for the S4 only")
        val ch = b.cameraChannel(sn)
        val s = b.controlSession(sn)
        if (!s.hasLevel2Key) s.awaitLevel2(8_000)
        val firstDone = CompletableDeferred<Int>()
        val secondDone = CompletableDeferred<Int>()
        val l: (P2PFrame) -> Unit = { f ->
            val j = f.json
            if (f.commandId == Cmd.NOTIFY_PAYLOAD && j["cmd"].int == WIFI_SIGNAL) {
                j["payload"]["value"].int?.let { v -> if (!firstDone.complete(v)) secondDone.complete(v) }
            }
        }
        s.frameListeners += l
        try {
            if (!s.sendCommand(WIFI_SIGNAL, ch)) throw IllegalStateException("the signal test wasn't sent (session not ready)")
            val v1 = withTimeoutOrNull(8_000) { firstDone.await() } ?: throw IllegalStateException("the camera didn't answer the signal test")
            runCatching { first(v1) }
            return withTimeoutOrNull(16_000) { secondDone.await() } ?: v1
        } finally {
            s.frameListeners -= l
        }
    }
}
