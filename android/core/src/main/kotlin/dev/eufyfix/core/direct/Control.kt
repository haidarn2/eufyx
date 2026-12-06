package dev.eufyfix.core.direct

import dev.eufyfix.core.api.PtzOp
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlin.math.roundToInt

class CommandRefusedException(message: String, val code: Int?) : Exception(message)

/**
 * Camera commands on the station's control session (HomeBase 3: level-2 sealed).
 *
 * PTZ (SDK `PTZ_CMD`, index.js ~7322–7425; server.mjs for aim/presets):
 *  - move: 1700 / 6030 `{cmd_type:1, rotate_type: left 1 | right 2 | up 3 | down 4, zoom:1}`
 *  - zoom: 1350 / 6203 `{x:0, y:0, w:0, h:0, offset:false, orgZoom:0, dstZoom}` (mValue3 0)
 *  - preview (move to a preset without touching it): 1700 / 6035 `{value: id}`. Never 6032 "goto": on the S4 its
 *    frame is the save frame and overwrites the slot. Only sent as an explicit save (SavePreset: 6097 thumbnail,
 *    then 6032), from the user's long-press on a preset.
 *  - home: the preset list (1700 / 6034 `{value:0}` → notify `{points:[…]}`), the `isdefault` slot (else the first
 *    enabled), then preview.
 *  - aim: 1350 / 6475 `{func:1, id:0, x, y, w:0, h:0, camera_id:0}` on the wide lens, after server.mjs's measured
 *    landing-error correction for the S4.
 * Settings: `nightVision` → 1350 / 1277 `{channel, night_sion}` (or 1013 as an int pair when the camera reports 2002).
 * Each command waits for the station's 4-byte result for (command id, channel); 0 = done.
 */
internal object Control {
    private val ROTATE = mapOf("left" to 1, "right" to 2, "up" to 3, "down" to 4)
    private const val PTZ_ROTATE = 6030
    private const val PTZ_ZOOM = 6203
    private const val PTZ_PRESET_QUERY = 6034
    private const val PTZ_PRESET_PREVIEW = 6035
    private const val PTZ_GO_ANYWHERE = 6475
    private const val PTZ_PRESET_PIC = 6097
    private const val PTZ_PRESET_SAVE = 6032 // = "goto" on other cameras; on the S4 it stores the slot
    private const val NIGHT_VISION_TYPE = 1277
    private const val IC_NIGHT_VISION_TYPE = 1013

    /** Send, then wait for the result code of (commandId, channel); one retry on codes 1–20 (SDK `WRITE_ANSWER`). */
    private suspend fun answered(session: P2PSession, commandId: Int, channel: Int, timeoutMs: Long = 10_000, send: () -> Boolean) {
        for (attempt in 0..1) {
            val result = CompletableDeferred<Int>()
            val l: (P2PFrame) -> Unit = { f -> if (f.commandId == commandId && f.channel == channel) session.resultCode(f)?.let { result.complete(it) } }
            session.frameListeners += l
            try {
                if (!send()) throw IllegalStateException("command $commandId not sent (session not ready)")
                val code = withTimeoutOrNull(timeoutMs) { result.await() } ?: throw CommandRefusedException("no answer to command $commandId", null)
                if (code == 0) return
                if (attempt == 0 && code in 1..20) continue
                throw CommandRefusedException("command $commandId refused: $code", code)
            } finally {
                session.frameListeners -= l
            }
        }
    }

    private suspend fun control1700(b: DirectBackend, sn: String, commandType: Int, data: Map<String, Any?>) {
        val ch = b.cameraChannel(sn)
        val s = b.controlSession(sn)
        val json = jsonString(linkedMapOf("commandType" to commandType, "data" to data))
        answered(s, Cmd.CONTROL_PAYLOAD, ch) {
            if (s.hasLevel2Key) s.sendRawLevel2(json.toByteArray(), ch, Cmd.CONTROL_PAYLOAD) else s.sendStringCommand(Cmd.CONTROL_PAYLOAD, json, ch)
        }
    }

    private suspend fun setPayload(b: DirectBackend, sn: String, cmd: Int, payload: Map<String, Any?>, mValue3: Int = 0, channel: Int? = null) {
        val ch = channel ?: b.cameraChannel(sn)
        val s = b.controlSession(sn)
        if (!s.hasLevel2Key) {
            s.sendSetPayloadLevel1(cmd, payload, ch)
            return
        }
        answered(s, Cmd.SET_PAYLOAD, ch) { s.sendControlLevel2(cmd, ch, payload, mValue3) }
    }

    /** A 1700 query answered by a notify `{cmd: commandType, payload}`. */
    private suspend fun controlQuery(b: DirectBackend, sn: String, commandType: Int, data: Map<String, Any?>, timeoutMs: Long = 8_000): JsonElement {
        val ch = b.cameraChannel(sn)
        val s = b.controlSession(sn)
        val done = CompletableDeferred<JsonElement>()
        val l: (P2PFrame) -> Unit = { f -> val j = f.json; if (j["cmd"].int == commandType && j["payload"] is JsonObject) done.complete(j["payload"]!!) }
        s.frameListeners += l
        try {
            s.sendControl(commandType, data, ch)
            return withTimeoutOrNull(timeoutMs) { done.await() } ?: throw IllegalStateException("no answer to query $commandType")
        } finally {
            s.frameListeners -= l
        }
    }

    suspend fun presets(b: DirectBackend, sn: String): List<JsonElement> =
        controlQuery(b, sn, PTZ_PRESET_QUERY, mapOf("value" to 0))["points"].arr ?: emptyList()

    suspend fun ptz(b: DirectBackend, sn: String, op: PtzOp) {
        val dev = b.info(sn).device
        if (!dev.hasPtz) throw UnsupportedOperationException("$sn has no pan/tilt")
        when (op) {
            is PtzOp.Move -> {
                val dir = ROTATE[op.direction] ?: throw IllegalArgumentException("direction must be left/right/up/down")
                control1700(b, sn, PTZ_ROTATE, linkedMapOf("cmd_type" to 1, "rotate_type" to dir, "zoom" to 1))
            }
            is PtzOp.Zoom -> {
                require(op.level in 1..16) { "zoom must be 1–16" }
                setPayload(b, sn, PTZ_ZOOM, linkedMapOf("x" to 0, "y" to 0, "w" to 0, "h" to 0, "offset" to false, "orgZoom" to 0, "dstZoom" to op.level))
            }
            is PtzOp.Preview -> {
                require(op.preset in 0..15) { "preset must be 0–15" }
                control1700(b, sn, PTZ_PRESET_PREVIEW, mapOf("value" to op.preset))
            }
            PtzOp.Home -> {
                val points = presets(b, sn)
                fun idOf(p: JsonElement) = (p["index"] ?: p["id"] ?: p["value"]).int
                val enabled = points.filter { (it["enable"].int ?: (if (it["enable"].bool == true) 1 else 0)) != 0 }
                val home = enabled.firstOrNull { (it["isdefault"].int ?: (if (it["isdefault"].bool == true) 1 else 0)) != 0 } ?: enabled.firstOrNull()
                val id = home?.let(::idOf) ?: throw IllegalStateException("no home preset saved")
                control1700(b, sn, PTZ_PRESET_PREVIEW, mapOf("value" to id))
            }
            is PtzOp.SavePreset -> {
                // As the eufy app saves one (SDK `presetSave`): the slot's thumbnail first, then the save frame.
                require(op.preset in 0..15) { "preset must be 0–15" }
                control1700(b, sn, PTZ_PRESET_PIC, mapOf("value" to op.preset))
                control1700(b, sn, PTZ_PRESET_SAVE, linkedMapOf("settingstate" to 0, "value" to op.preset))
            }
            is PtzOp.Aim -> {
                require(op.x in 0.0..1.0 && op.y in 0.0..1.0) { "x and y must be 0..1" }
                val (x, y) = correctAim(op.x, op.y)
                setPayload(b, sn, PTZ_GO_ANYWHERE, linkedMapOf("func" to 1, "id" to 0, "x" to round3(x), "y" to round3(y), "w" to 0, "h" to 0, "camera_id" to 0))
            }
        }
    }

    private fun round3(v: Double) = (v * 1000).roundToInt() / 1000.0

    // Measured on this S4 (server.mjs): landing error of an aimed point at 1×, by the target's height in the wide view.
    private const val AIM_ERR_X = 0.04
    private val AIM_ERR_Y = listOf(0.3 to -0.21, 0.55 to -0.096, 0.8 to -0.067)

    fun correctAim(x: Double, y: Double): Pair<Double, Double> {
        val t = AIM_ERR_Y
        val ey = when {
            y <= t.first().first -> t.first().second
            y >= t.last().first -> t.last().second
            else -> {
                val i = t.indexOfFirst { it.first >= y }
                val (y0, e0) = t[i - 1]; val (y1, e1) = t[i]
                e0 + (y - y0) / (y1 - y0) * (e1 - e0)
            }
        }
        return (x + AIM_ERR_X).coerceIn(0.0, 1.0) to (y + ey).coerceIn(0.0, 1.0)
    }

    private val NV_NAMES = mapOf("off" to 0, "infrared" to 1, "full color" to 2, "fullcolor" to 2, "spotlight" to 2, "color" to 2)

    suspend fun setProperty(b: DirectBackend, sn: String, name: String, value: Any) {
        val info = b.info(sn)
        when (name) {
            "nightVision" -> {
                val nv = when (value) {
                    is Number -> value.toInt()
                    is String -> value.toIntOrNull() ?: NV_NAMES[value.lowercase()] ?: throw IllegalArgumentException("unknown night vision mode $value")
                    else -> throw IllegalArgumentException("nightVision takes 0 (off), 1 (infrared) or 2 (full colour)")
                }
                val on2002 = info.params.containsKey(2002) && !info.params.containsKey(NIGHT_VISION_TYPE)
                if (on2002) {
                    require(nv in 0..3) { "nightVision must be 0–3" }
                    val ch = b.cameraChannel(sn)
                    val s = b.controlSession(sn)
                    s.sendIntString(IC_NIGHT_VISION_TYPE, nv, ch, "", ch) // SDK: int-pair form, no answer awaited
                } else {
                    require(nv in 0..2) { "nightVision must be 0 (off), 1 (infrared) or 2 (full colour)" }
                    // SDK: envelope on channel 0, the camera's channel inside the payload.
                    setPayload(b, sn, NIGHT_VISION_TYPE, linkedMapOf("channel" to b.cameraChannel(sn), "night_sion" to nv), channel = 0)
                }
            }
            else -> throw UnsupportedOperationException("setting $name is not supported by the native backend (supported: nightVision)")
        }
    }
}
