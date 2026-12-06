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
 * On/off (`enabled`, see [powerWire]): 1350 / 6250 `{switch: 0 on | 1 off}` (S4), or the direct binary 1035 frame with
 * value 0 on | 1 off (battery cameras), as eufy's plugins send `camera_on_off` for a HomeBase camera.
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
    private const val CAMERA_SWITCH = 1035 // CMD_DEVS_SWITCH: a disable bit (0 = on) on these cameras
    private const val APP_PRIVACY = 6250 // COMMAND_APP_PRIVACY: `{switch}`, 1 = privacy = off

    /**
     * SDK `POWER_WIRE` (index.js ~6060, from the vendor bundles): the param a camera's on/off is written to, per
     * model, `standalone/HomeBase` ("-" = the app offers no switch). Models not listed use 1035.
     */
    private val POWER_WIRE: Map<String, String> = buildMap {
        fun group(wires: String, models: String) = models.split(' ').forEach { put(it, wires) }
        group("1035/6250", "T6310 T8352 T8354 T8400 T8401 T8410 T8411 T8416 T8417 T8419 T8441 T8442 T85M0 T85V0 T8W11 T8W11C")
        group("6250", "T8162 T8172 T817L")
        group("6250/1035", "T8110 T8110E T814X")
        group("6090/6250", "T8410C T8414")
        group("1035/-", "T8452 T8453")
        group("-/1035", "T81A0")
        group("-", "T7401 T84A1 T8790")
    }

    /**
     * The param that switches this camera on/off on its HomeBase (6250 or 1035), or null when the control isn't
     * offered: not a HomeBase camera, a model eufy gives no switch, an indoor/floodlight model whose 1035 is an
     * enable bit (SDK `isEnableBitPolarity`, not handled here), or an S350 on a HomeBase (SDK: a multi-frame
     * privacy burst, not ported). Checked against eufy's T8172 (`camera_on_off` → SET_PAYLOAD / COMMAND_APP_PRIVACY
     * `{switch: !on}`), T8160 and T8600 (`CameraOnOffParser` v4 → CAMERA_SWITCH `{switch: !on}`) plugins.
     */
    fun powerWire(model: String, attached: Boolean, deviceType: Int?): Int? {
        if (!attached || deviceType == 104) return null
        val m = model.trim().uppercase()
        val arms = (POWER_WIRE[m] ?: "1035").split('/')
        return when (arms.last()) { // the HomeBase arm
            "6250" -> APP_PRIVACY
            "1035" -> if (m.startsWith("T84")) null else CAMERA_SWITCH
            else -> null // "-", and 6090 (a standalone indoor camera's)
        }
    }

    fun asOn(value: Any): Boolean = when (value) {
        is Boolean -> value
        is Number -> value.toInt() != 0
        is String -> value.toBooleanStrictOrNull() ?: throw IllegalArgumentException("enabled takes true or false")
        else -> throw IllegalArgumentException("enabled takes true or false")
    }

    /**
     * Switch a HomeBase camera on or off, and wait for the station's result code (0 = done). Level-2 only: on a
     * HomeBase the eufy app always sends these sealed, and an unanswered level-1 copy couldn't be checked.
     */
    suspend fun setPower(b: DirectBackend, sn: String, on: Boolean) {
        val info = b.info(sn)
        val wire = powerWire(info.model, info.attached, info.raw["device_type"].int)
            ?: throw UnsupportedOperationException("${info.device.name} can't be switched on/off from here")
        val ch = b.cameraChannel(sn)
        val s = b.controlSession(sn)
        if (!s.hasLevel2Key && !s.awaitLevel2(8_000)) throw IllegalStateException("the HomeBase session isn't ready (no level-2 key)")
        val off = if (on) 0 else 1
        when (wire) {
            // SDK powerCommand → setPayload(6250, {switch}, mValue3 0, camera channel), answered under 1350.
            APP_PRIVACY -> answered(s, Cmd.SET_PAYLOAD, ch, 15_000) { s.sendControlLevel2(APP_PRIVACY, ch, linkedMapOf("switch" to off), mValue3 = 0) }
            // SDK sendDirectBinary: `[channel][value][account_id]` at signCode 8, outer command 1035, answered under 1035.
            else -> answered(s, CAMERA_SWITCH, ch, 15_000) { s.sendRawLevel2(P2PWire.directBinaryBody(off, s.adminUserId, ch), ch, CAMERA_SWITCH) }
        }
    }

    private const val SET_DEVICE_NAME = 1217
    private const val STATION_CHANNEL = 255

    /**
     * Rename a camera: SDK `SET_DEVICE_NAME` (1217), the 261-byte body at signCode 8 on the station channel (255);
     * the HomeBase passes the name on to the cloud (no HTTP call). Only ever from the user's rename on the camera page.
     */
    suspend fun rename(b: DirectBackend, sn: String, name: String) {
        val clean = name.trim()
        require(clean.isNotEmpty()) { "the name can't be empty" }
        val ch = b.cameraChannel(sn)
        val s = b.controlSession(sn)
        if (!s.hasLevel2Key && !s.awaitLevel2(8_000)) throw IllegalStateException("the HomeBase session isn't ready (no level-2 key)")
        answered(s, SET_DEVICE_NAME, STATION_CHANNEL, 15_000) { s.sendRawLevel2(P2PWire.deviceNameBody(ch, clean, s.adminUserId), STATION_CHANNEL, SET_DEVICE_NAME) }
    }

    /** Send, then wait for the result code of (commandId, channel); one retry on codes 1–20 (SDK `WRITE_ANSWER`). */
    private suspend fun answered(session: P2PSession, commandId: Int, channel: Int, timeoutMs: Long = 10_000, send: () -> Boolean) {
        for (attempt in 0..1) {
            val result = CompletableDeferred<Int>()
            val l: (P2PFrame) -> Unit = { f ->
                // Diagnostics while a write waits: what the station says on this channel.
                if (f.commandId == commandId && f.channel == channel) {
                    val code = session.resultCode(f)
                    session.log("[control] $commandId ch$channel answered: ${f.data.size} B, sign ${f.signCode}, code ${code ?: "unread"}")
                    code?.let { result.complete(it) }
                }
            }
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

    /**
     * Move to preset [preset] (null: the home one) and set the zoom it was saved with; returns that zoom (1–8). The
     * preview (6035) only turns the lens, the zoom stays where it was, so a preset saved at 1× still showed 3× after
     * zooming in. Never 6032 "goto" (overwrites the slot on the S4).
     */
    suspend fun goToPreset(b: DirectBackend, sn: String, preset: Int?): Int {
        val dev = b.info(sn).device
        if (!dev.hasPtz) throw UnsupportedOperationException("$sn has no pan/tilt")
        require(preset == null || preset in 0..15) { "preset must be 0–15" }
        val points = presets(b, sn)
        fun flag(p: JsonElement, k: String) = (p[k].int ?: (if (p[k].bool == true) 1 else 0)) != 0
        fun idOf(p: JsonElement) = (p["index"] ?: p["id"] ?: p["value"]).int
        val enabled = points.filter { flag(it, "enable") }
        val point = if (preset == null) enabled.firstOrNull { flag(it, "isdefault") } ?: enabled.firstOrNull() else points.firstOrNull { idOf(it) == preset }
        val id = preset ?: point?.let(::idOf) ?: throw IllegalStateException("no home preset saved")
        val zoom = (point?.get("zoom").int ?: 1).coerceIn(1, 8)
        control1700(b, sn, PTZ_PRESET_PREVIEW, mapOf("value" to id))
        setPayload(b, sn, PTZ_ZOOM, linkedMapOf("x" to 0, "y" to 0, "w" to 0, "h" to 0, "offset" to false, "orgZoom" to 0, "dstZoom" to zoom))
        return zoom
    }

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
            is PtzOp.Preview -> goToPreset(b, sn, op.preset)
            PtzOp.Home -> goToPreset(b, sn, null)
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

    fun nightVisionValue(value: Any): Int = when (value) {
        is Number -> value.toInt()
        is String -> value.toIntOrNull() ?: NV_NAMES[value.lowercase()] ?: throw IllegalArgumentException("unknown night vision mode $value")
        else -> throw IllegalArgumentException("nightVision takes 0 (off), 1 (infrared) or 2 (full colour)")
    }

    /**
     * What the eufy app stores in the cloud after this write (its plugins' `update: {needUpdate, cmd, paramValue}`),
     * or null when it stores nothing we know of:
     *  - nightVision by 1277: `{cmd: NIGHT_VISION_TYPE (1277), paramValue: asIntToString(mode)}`;
     *  - on/off: `{cmd: COMMAND_APP_PRIVACY (6250) | CAMERA_SWITCH (1035), paramValue: "1" off | "0" on}`, the same
     *    param and value as the wire write ([powerWire]).
     * The older night vision write (1013, cameras reporting 2002) isn't answered by the station, so nothing is stored.
     */
    fun cloudParam(name: String, value: Any, model: String, attached: Boolean, deviceType: Int?, params: Set<Int>): EufyCloud.CloudParam? = when (name) {
        "nightVision" -> if (params.contains(2002) && !params.contains(NIGHT_VISION_TYPE)) null
            else EufyCloud.CloudParam(NIGHT_VISION_TYPE, nightVisionValue(value).toString())
        // On/off: not uploaded for now. The HomeBase reports it to the cloud itself, and the plugins' variants of this
        // action disagree; enable once the night-vision upload is confirmed on the real account:
        // "enabled" -> powerWire(model, attached, deviceType)?.let { EufyCloud.CloudParam(it, if (asOn(value)) "0" else "1") }
        else -> null
    }

    suspend fun setProperty(b: DirectBackend, sn: String, name: String, value: Any) {
        val info = b.info(sn)
        when (name) {
            "nightVision" -> {
                val nv = nightVisionValue(value)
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
            "enabled" -> setPower(b, sn, asOn(value))
            else -> throw UnsupportedOperationException("setting $name is not supported by the native backend (supported: nightVision, enabled)")
        }
    }
}
