package dev.eufyfix.core.direct

import dev.eufyfix.core.api.CameraSetting
import dev.eufyfix.core.api.CameraSetting.Kind
import dev.eufyfix.core.api.Snooze
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/**
 * Which camera settings each model offers and how each one is written: pure tables, unit-tested (DeviceSpecsTest).
 * Read from eufy's plugin scripts (reference/eufy-plugins: T8172 = S4, T8160 = eufyCam 3, T8600 = Garage) for a
 * camera attached to a HomeBase 3 (the plugins' non-"SINGLE" branch). The plugin's action → its output
 * `{cmd, subCmd?, params, update: {cmd, paramValue}}` maps to our wire like this:
 *  - `cmd: SET_PAYLOAD (1350), subCmd: X` → [Wire.Payload] (the 1350 envelope, inner cmd X, mValue3 0);
 *  - `cmd: DOOR_BELL_PAYLOAD (1700), subCmd: X` → [Wire.Control] (`{commandType: X, data: params}`);
 *  - `cmd: X` with one int value (`{value | enable | duration | interval | ledStatus, channel?}`) → [Wire.Direct], the
 *    level-2 int-string body `[channel][value][account_id]` under outer command X (how the SDK sends 1035 and how
 *    eufy-security-client sends 1011/1045/1210/1249/1250/1251 for HomeBase cameras);
 *  - `cmd: 1271` (snooze) → [Wire.Json], the bare JSON `{account_id, …}` under outer command 1271 (SDK, from a capture
 *    of the app's frame).
 * The cloud upload is the plugin's `update` (plus `extUpdates`): `{param_type, param_value as text}`.
 */
internal object DeviceSpecs {
    /** One P2P frame of a write. */
    sealed interface Wire {
        /** 1350 envelope `{account_id, cmd, mChannel: channel, mValue3, payload}`, answered under 1350 on [channel]. */
        data class Payload(val cmd: Int, val payload: Map<String, Any?>, val channel: Int, val mValue3: Int = 0) : Wire
        /** 1700 `{commandType, data}` on [channel], answered under 1700. */
        data class Control(val commandType: Int, val data: Map<String, Any?>, val channel: Int) : Wire
        /** `[channel][value][account_id]` under outer command [cmd] on [channel] (signCode 8), answered under [cmd]. */
        data class Direct(val cmd: Int, val value: Int, val channel: Int) : Wire
        /**
         * Bare JSON `{account_id, …fields}` under outer command [cmd] on [channel]; [accountKey] names the account
         * field (1204's is `account`).
         */
        data class Json(val cmd: Int, val fields: Map<String, Any?>, val channel: Int, val accountKey: String = "account_id") : Wire
    }

    /**
     * What a write sends, uploads to the cloud afterwards, and changes in the held station table. [check] tells from a
     * fresh table whether the write took, where the station keeps the value in another form than the one sent (zones);
     * else the [table] values are compared as text.
     */
    class Plan(
        val wires: List<Wire>,
        val cloud: List<EufyCloud.CloudParam>,
        val table: Map<Int, String>,
        val check: ((Map<Int, String>) -> Boolean)? = null,
    )

    /** What a write needs to know besides the value ([account]: the admin user id, for a body that carries it). */
    class Ctx(val model: String, val channel: Int, val nowSec: Long, val params: Map<Int, String> = emptyMap(), val account: String? = null)

    class Spec(
        val key: String,
        val group: String,
        val label: String,
        val kind: Kind,
        val options: List<CameraSetting.Option> = emptyList(),
        val help: String? = null,
        val read: (Map<Int, String>) -> Int?,
        val plan: (Ctx, Int) -> Plan,
    ) {
        fun setting(params: Map<Int, String>) = CameraSetting(key, group, label, kind, read(params), options, help)
    }

    // ---- params ----------------------------------------------------------------------------------------------

    /** A param's value as a whole number ("1", "60", "true"), or null. */
    fun num(v: String?): Int? {
        val t = v?.trim()?.trim('"') ?: return null
        return t.toIntOrNull() ?: t.toLongOrNull()?.toInt() ?: t.toDoubleOrNull()?.toInt() ?: when (t.lowercase()) { "true" -> 1; "false" -> 0; else -> null }
    }

    private fun raw(id: Int): (Map<Int, String>) -> Int? = { num(it[id]) }
    private fun onOff(id: Int): (Map<Int, String>) -> Int? = { m -> num(m[id])?.let { if (it != 0) 1 else 0 } }
    /** Stored inverted (0 = on): 1251 end clip early, 1288 record_mute. */
    private fun inverted(id: Int): (Map<Int, String>) -> Int? = { m -> num(m[id])?.let { if (it == 0) 1 else 0 } }
    private fun opt(vararg pairs: Pair<Int, String>) = pairs.map { CameraSetting.Option(it.first, it.second) }
    private fun cp(id: Int, value: Any) = EufyCloud.CloudParam(id, value.toString())
    private fun plan(wire: Wire, cloud: List<EufyCloud.CloudParam>, vararg table: Pair<Int, String>) = Plan(listOf(wire), cloud, mapOf(*table))

    // ---- the settings --------------------------------------------------------------------------------------------

    const val MOTION_ENABLE = 6040 // INDOOR_MOTION_ENABLE (S4, Garage): 1700 {status}
    const val PIR_SWITCH = 1011 // battery cameras: direct {enable}
    const val PIR_SENSITIVITY = 1210 // APP_CMD_SET_PIRSENSITIVITY: direct {value: "1".."7", channel}
    const val SENSITIVITY_SOLO = 6070 // the S4's extra upload for 1210
    const val MOTION_SENSITIVITY = 1276 // Garage: 1350 {channel, sensitivity}
    const val AI_DETECT_TYPE = 1298
    const val RECORD_DURATION = 1249
    const val RECORD_INTERVAL = 1250
    const val RECORD_AUTO_STOP = 1251
    const val PRE_RECORD = 6257
    const val AUDIO_RECORDING = 1288 // DOORBELL_AUDIO_RECORDING_SWITCH {record_mute, channel}, inverted
    const val CONTINUOUS = 6010
    const val LED = 1045 // SET_LED_STATUS {ledStatus}
    const val NOTIFY_ALL = 6027 // INDOOR_NOTIFY_ALL
    const val SNOOZE = 1271
    const val LIVE_QUALITY_S4 = 2730 // APP_CMD_MULTICAM_SET_VIDEO_QUAILTY: 1350 {quality, mode: -1, primary_view: -1}
    const val LIVE_QUALITY_OTHER = 1705 // STREAMING_QUALITY_OTHER (T8160): direct {quality}
    const val SNAPSHOT = 6453 // APP_CMD_SET_SNAPSHOT ("Smart Snapshot"): 1350 {enable, interval (s)}

    private val SENSITIVITY = opt(1 to "1 (lowest)", 2 to "2", 3 to "3", 4 to "4 (default)", 5 to "5", 6 to "6", 7 to "7 (highest)")
    private val CLIP_LENGTHS = opt(10 to "10 s", 20 to "20 s", 30 to "30 s", 45 to "45 s", 60 to "1 min", 90 to "1.5 min", 120 to "2 min", 180 to "3 min")
    private val RETRIGGER = opt(0 to "None", 5 to "5 s", 10 to "10 s", 15 to "15 s", 20 to "20 s", 30 to "30 s", 45 to "45 s", 60 to "1 min")
    /** 1298 bits (plugin `{1:3, 2:4, 3:8, 4:32768}`): person = 1|2, vehicle 4, pet 8, all other motion 32768. */
    private val DETECTION = opt(3 to "Person", 4 to "Vehicle", 8 to "Pet", 32768 to "All other motion")
    /** 6027 bits (plugin NotificationAiSwitchParser6027): the S4's per-type notification switches. */
    private val NOTIFY_TYPES_S4 = opt(2 to "Person", 512 to "Vehicle", 4 to "Pet", 1 to "Other motion", 16 to "Sound", 65536 to "Face")
    private const val NOTIFY_MASK = 524287 // the plugin clears a bit with `a &= 524287 ^ bit`

    /**
     * Live view resolution, S4 (LiveStreamingResolutionParser v6). The options and their wire values are eufy's own
     * thing description (`get_things_list`, `live_streaming_resolution`). 2730 holds base64 JSON
     * `{mode_0: {quality}, mode_1: {quality}, cur_mode}`: the active view mode's quality is mode_0's when cur_mode is
     * 0, 1 or -1, else mode_1's (`_assignLive2730`); the write changes only that one and keeps the rest.
     */
    private fun liveResolutionS4() = Spec(
        "liveResolution", "Video", "Live view resolution", Kind.CHOICE,
        opt(0 to "Auto", 4 to "4K Ultra", 3 to "2K HD", 2 to "Full HD (1080p)", 1 to "720p"),
        read = { m -> quality2730(m[LIVE_QUALITY_S4]) },
        plan = { c, v ->
            val wire = Wire.Payload(LIVE_QUALITY_S4, linkedMapOf("quality" to v, "mode" to -1, "primary_view" to -1), c.channel)
            val cur = jsonParam(c.params[LIVE_QUALITY_S4])
            if (cur == null) Plan(listOf(wire), emptyList(), emptyMap())
            else {
                // The stored JSON with the active mode's quality changed (as the plugin uploads it).
                val mode = activeMode2730(cur)
                val inner = (cur[mode] as? JsonObject) ?: JsonObject(emptyMap())
                val text = JsonObject(cur + (mode to JsonObject(inner + ("quality" to JsonPrimitive(v))))).toString()
                val b64 = java.util.Base64.getEncoder().encodeToString(text.toByteArray())
                Plan(listOf(wire), listOf(cp(LIVE_QUALITY_S4, b64)), mapOf(LIVE_QUALITY_S4 to text))
            }
        },
    )

    /** Live view resolution, battery cameras (v16): 1705, eufy's values 5 Auto, 6 Low, 7 Medium, 8 High, 10 4K. */
    private fun liveResolution1705() = Spec(
        "liveResolution", "Video", "Live view resolution", Kind.CHOICE,
        opt(5 to "Auto", 10 to "4K Ultra", 8 to "High", 7 to "Medium", 6 to "Low"),
        // 0–3 are the same steps without high compression (the plugin shows them as Auto); read as their match.
        read = { m -> num(m[LIVE_QUALITY_OTHER])?.let { if (it in 0..3) it + 5 else it } },
        plan = { c, v -> plan(Wire.Direct(LIVE_QUALITY_OTHER, v, c.channel), listOf(cp(LIVE_QUALITY_OTHER, v)), LIVE_QUALITY_OTHER to "$v") },
    )

    /**
     * "Smart Snapshot" (CameraSnapshotSettingParser): a still every N seconds, stored on the HomeBase. 6453 is JSON
     * (base64 in the cloud) `{enable, interval}`; eufy's default is `{enable: 0, interval: 1800}`.
     */
    private fun snapshot() = Spec(
        "snapshot", "Recording", "Timed snapshots", Kind.CHOICE,
        opt(0 to "Off", 600 to "Every 10 min", 900 to "Every 15 min", 1800 to "Every 30 min", 3600 to "Every hour"),
        help = "A still picture on the HomeBase every so often",
        read = { m -> snapshotOf(m[SNAPSHOT]) },
        plan = { c, v ->
            val json = jsonString(linkedMapOf("enable" to if (v > 0) 1 else 0, "interval" to if (v > 0) v else 1800))
            val b64 = java.util.Base64.getEncoder().encodeToString(json.toByteArray())
            plan(Wire.Payload(SNAPSHOT, linkedMapOf("enable" to if (v > 0) 1 else 0, "interval" to if (v > 0) v else 1800), c.channel), listOf(cp(SNAPSHOT, b64)), SNAPSHOT to json)
        },
    )

    /** A JSON param that may be base64 (the cloud's copy) or plain (the station table's). */
    private fun jsonParam(v: String?): JsonObject? {
        val t = v?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val text = if (t.startsWith("{")) t else runCatching { String(base64Lenient(t), Charsets.UTF_8).replace(" ", "") }.getOrNull() ?: return null
        return parseJsonOrNull(text.trim()) as? JsonObject
    }

    fun snapshotOf(v: String?): Int? {
        val o = jsonParam(v) ?: return null
        val on = o["enable"].long ?: return null
        return if (on == 0L) 0 else (o["interval"].long ?: 1800L).toInt()
    }

    private fun activeMode2730(o: JsonObject) = when (o["cur_mode"].long) { 0L, 1L, -1L, null -> "mode_0"; else -> "mode_1" }

    fun quality2730(v: String?): Int? {
        val o = jsonParam(v) ?: return null
        return (o[activeMode2730(o)] as? JsonObject)?.get("quality").long?.toInt()
    }

    private fun motion6040() = Spec(
        "motionDetection", "Detection", "Motion detection", Kind.SWITCH, help = "Detect and record motion",
        read = onOff(MOTION_ENABLE),
        plan = { c, v -> plan(Wire.Control(MOTION_ENABLE, mapOf("status" to v), c.channel), listOf(cp(MOTION_ENABLE, v)), MOTION_ENABLE to "$v") },
    )

    private fun motion1011() = Spec(
        "motionDetection", "Detection", "Motion detection", Kind.SWITCH, help = "Detect and record motion",
        read = { m -> onOff(PIR_SWITCH)(m) ?: onOff(MOTION_ENABLE)(m) },
        plan = { c, v -> plan(Wire.Direct(PIR_SWITCH, v, c.channel), listOf(cp(PIR_SWITCH, v)), PIR_SWITCH to "$v") },
    )

    /** S4 (DetectionSensitivityV2Parser v2, not SINGLE) and T8160: 1210 `{value: "N", channel}`; the S4 also uploads 6070. */
    private fun sensitivity1210(alsoSolo: Boolean) = Spec(
        "sensitivity", "Detection", "Motion sensitivity", Kind.CHOICE, SENSITIVITY,
        read = { m -> raw(PIR_SENSITIVITY)(m)?.takeIf { it in 1..7 } },
        plan = { c, v ->
            plan(
                Wire.Direct(PIR_SENSITIVITY, v, c.channel),
                listOfNotNull(cp(PIR_SENSITIVITY, v), if (alsoSolo) cp(SENSITIVITY_SOLO, v) else null),
                PIR_SENSITIVITY to "$v",
            )
        },
    )

    /** Garage (inline in its base module): 1350/1276 `{channel, sensitivity}`. */
    private fun sensitivity1276() = Spec(
        "sensitivity", "Detection", "Motion sensitivity", Kind.CHOICE, SENSITIVITY,
        read = { m -> raw(MOTION_SENSITIVITY)(m)?.takeIf { it in 1..7 } },
        plan = { c, v -> plan(Wire.Payload(MOTION_SENSITIVITY, linkedMapOf("channel" to c.channel, "sensitivity" to v), c.channel), listOf(cp(MOTION_SENSITIVITY, v)), MOTION_SENSITIVITY to "$v") },
    )

    /** 1350/1298 `{ai_detect_type, channel}`, envelope on channel 0 (as for 1277); other bits are kept as they are. */
    private fun detectionTypes() = Spec(
        "detectionTypes", "Detection", "Detect", Kind.FLAGS, DETECTION, help = "What starts a recording",
        read = { m -> m[AI_DETECT_TYPE]?.let { v -> num(v) ?: (parseJsonOrNull(v) as? JsonObject)?.get("ai_detect_type").int } },
        plan = { c, v -> plan(Wire.Payload(AI_DETECT_TYPE, linkedMapOf("ai_detect_type" to v, "channel" to c.channel), 0), listOf(cp(AI_DETECT_TYPE, v)), AI_DETECT_TYPE to "$v") },
    )

    private fun clipLength() = Spec(
        "clipLength", "Recording", "Clip length", Kind.CHOICE, CLIP_LENGTHS, help = "How long an event recording runs",
        read = raw(RECORD_DURATION),
        plan = { c, v -> plan(Wire.Direct(RECORD_DURATION, v, c.channel), listOf(cp(RECORD_DURATION, v)), RECORD_DURATION to "$v") },
    )

    private fun retrigger() = Spec(
        "retrigger", "Recording", "Retrigger interval", Kind.CHOICE, RETRIGGER,
        help = "Wait before the next recording (and notification)",
        read = raw(RECORD_INTERVAL),
        plan = { c, v -> plan(Wire.Direct(RECORD_INTERVAL, v, c.channel), listOf(cp(RECORD_INTERVAL, v)), RECORD_INTERVAL to "$v") },
    )

    /** 1251 `{enable: !on}`: stored inverted (0 = end early). */
    private fun endClipEarly() = Spec(
        "endClipEarly", "Recording", "End clip early", Kind.SWITCH, help = "Stop recording when the motion stops",
        read = inverted(RECORD_AUTO_STOP),
        plan = { c, v -> val raw = 1 - v; plan(Wire.Direct(RECORD_AUTO_STOP, raw, c.channel), listOf(cp(RECORD_AUTO_STOP, raw)), RECORD_AUTO_STOP to "$raw") },
    )

    private fun preRecord() = Spec(
        "preRecord", "Recording", "Pre-recording", Kind.SWITCH, help = "Keep the seconds before the motion too",
        read = onOff(PRE_RECORD),
        plan = { c, v -> plan(Wire.Payload(PRE_RECORD, mapOf("value" to v), c.channel), listOf(cp(PRE_RECORD, v)), PRE_RECORD to "$v") },
    )

    /** 1350/1288 `{record_mute: !on, channel}` (HomeBase branch of AudioRecordingOnOffParser v1). */
    private fun audioRecording() = Spec(
        "audioRecording", "Recording", "Record audio", Kind.SWITCH, help = "Sound in the recordings",
        read = { m -> inverted(AUDIO_RECORDING)(m) ?: onOff(6012)(m) },
        plan = { c, v -> val mute = 1 - v; plan(Wire.Payload(AUDIO_RECORDING, linkedMapOf("record_mute" to mute, "channel" to c.channel), c.channel), listOf(cp(AUDIO_RECORDING, mute)), AUDIO_RECORDING to "$mute") },
    )

    /** 1700/6010 `{enable}`; on when 6010 is 1 or 2. */
    private fun continuous() = Spec(
        "continuous", "Recording", "24/7 recording", Kind.SWITCH, help = "Record all the time to the HomeBase",
        read = { m -> num(m[CONTINUOUS])?.let { if (it == 1 || it == 2) 1 else 0 } },
        plan = { c, v -> plan(Wire.Control(CONTINUOUS, mapOf("enable" to v), c.channel), listOf(cp(CONTINUOUS, v)), CONTINUOUS to "$v") },
    )

    /** HomeBase branch of LedOnOffParser: 1045 `{ledStatus}`. */
    private fun statusLed() = Spec(
        "statusLed", "Indicators", "Status light", Kind.SWITCH, help = "The light on the camera",
        read = onOff(LED),
        plan = { c, v -> plan(Wire.Direct(LED, v, c.channel), listOf(cp(LED, v)), LED to "$v") },
    )

    /** S4: NotificationAiSwitchParser6027 v1, one bit per type, sent whole: 1350/6027 `{onoff}`. */
    private fun notifyTypesS4() = Spec(
        "notifyTypes", "Notifications", "Notify me about", Kind.FLAGS, NOTIFY_TYPES_S4,
        read = raw(NOTIFY_ALL),
        plan = { c, v -> val n = v and NOTIFY_MASK; plan(Wire.Payload(NOTIFY_ALL, mapOf("onoff" to n), c.channel), listOf(cp(NOTIFY_ALL, n)), NOTIFY_ALL to "$n") },
    )

    /** Garage: the plain NotificationAiSwitchParser, one switch for all types: 1350/6027 `{value: 0|1}`. */
    private fun notifyGarage() = Spec(
        "notifications", "Notifications", "Notifications", Kind.SWITCH, help = "Send this camera's notifications",
        read = onOff(NOTIFY_ALL),
        plan = { c, v -> plan(Wire.Payload(NOTIFY_ALL, mapOf("value" to v), c.channel), listOf(cp(NOTIFY_ALL, v)), NOTIFY_ALL to "$v") },
    )

    val S4_SPECS: List<Spec> by lazy {
        listOf(motion6040(), sensitivity1210(alsoSolo = true), detectionTypes(), clipLength(), retrigger(), endClipEarly(), preRecord(), audioRecording(), continuous(), snapshot(), liveResolutionS4(), statusLed(), notifyTypesS4())
    }
    val BATTERY_SPECS: List<Spec> by lazy {
        listOf(motion1011(), sensitivity1210(alsoSolo = false), detectionTypes(), clipLength(), retrigger(), endClipEarly(), preRecord(), audioRecording(), liveResolution1705(), statusLed())
    }
    val GARAGE_SPECS: List<Spec> by lazy {
        listOf(motion6040(), sensitivity1276(), detectionTypes(), clipLength(), retrigger(), endClipEarly(), audioRecording(), statusLed(), notifyGarage())
    }

    const val S4 = "T8172"
    const val BATTERY = "T8160"
    const val GARAGE = "T8600"

    fun family(model: String): String? = model.trim().uppercase().let { m -> listOf(S4, BATTERY, GARAGE).firstOrNull { m.startsWith(it) } }

    /** The settings eufy's plugin offers for this model, in page order. */
    fun specs(model: String): List<Spec> = when (family(model)) {
        S4 -> S4_SPECS
        BATTERY -> BATTERY_SPECS
        GARAGE -> GARAGE_SPECS
        else -> emptyList()
    }

    /** The model's settings with their current values; ones the camera reports no value for are left out. */
    fun settings(model: String, params: Map<Int, String>): List<CameraSetting> = specs(model).map { it.setting(params) }.filter { it.value != null }

    fun plan(key: String, value: Int, ctx: Ctx): Plan {
        val spec = specs(ctx.model).firstOrNull { it.key == key } ?: throw UnsupportedOperationException("$key can't be changed on a ${ctx.model}")
        when (spec.kind) {
            Kind.CHOICE -> require(spec.options.any { it.value == value }) { "${spec.label}: $value isn't one of ${spec.options.map { it.value }}" }
            Kind.SWITCH -> require(value == 0 || value == 1) { "${spec.label} takes 0 or 1" }
            Kind.FLAGS -> require(value >= 0) { "${spec.label}: a bitmask can't be negative" }
        }
        return spec.plan(ctx, value)
    }

    // ---- snooze (DeviceSnoozeTimeParser, the same in all three plugins) --------------------------------------------

    /** The lengths the app offers (minutes): 15 min, 30 min, 1 h, 2 h, 6 h, 12 h. */
    val SNOOZE_MINUTES = listOf(15, 30, 60, 120, 360, 720)

    fun canSnooze(model: String) = family(model) != null

    /**
     * 1271 as bare JSON on the camera's channel: `{account_id, snooze_time (s), startTime (epoch s), chime_onoff,
     * homebase_onoff, motion_notify_onoff}` (on/off as the SDK's capture of the app: motion notifications snoozed, the
     * chime and HomeBase not); cancel = `{account_id, snooze_time: 0}`. Cloud: 1271 = base64 of `{"snooze_time":N}`.
     * The held table gets the full JSON, so the page can show the end time until the station's own table comes.
     */
    fun snoozePlan(c: Ctx, minutes: Int): Plan {
        require(minutes == 0 || minutes in SNOOZE_MINUTES) { "snooze for one of $SNOOZE_MINUTES minutes (or 0 to cancel)" }
        val secs = minutes * 60
        val fields: Map<String, Any?> = if (secs == 0) linkedMapOf("snooze_time" to 0)
        else linkedMapOf("snooze_time" to secs, "startTime" to c.nowSec, "chime_onoff" to 0, "homebase_onoff" to 0, "motion_notify_onoff" to 1)
        val cloud = java.util.Base64.getEncoder().encodeToString("{\"snooze_time\":$secs}".toByteArray())
        val held = if (secs == 0) "" else java.util.Base64.getEncoder().encodeToString(jsonString(mapOf("snooze_time" to secs, "startTime" to c.nowSec)).toByteArray())
        return Plan(listOf(Wire.Json(SNOOZE, fields, c.channel)), listOf(cp(SNOOZE, cloud)), mapOf(SNOOZE to held))
    }

    /**
     * The snooze a 1271 value describes (base64 or plain JSON), or null (none, or it has run out). As the plugin reads
     * it: a 10-digit `snooze_time` is the end time; else it's a length from `startTime`.
     */
    fun snoozeOf(v: String?, nowSec: Long): Snooze? {
        val t = v?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val text = if (t.startsWith("{")) t else runCatching { String(base64Lenient(t), Charsets.UTF_8).replace("\u0000", "") }.getOrNull() ?: return null
        val o = parseJsonOrNull(text.trim()) as? JsonObject ?: return null
        val st = o["snooze_time"].long ?: return null
        val start = o["startTime"].long ?: return null
        val end = if (st >= 1_000_000_000L) st else start + st
        if (start <= 0 || end <= start || end <= nowSec) return null
        return Snooze(start, ((end - start + 59) / 60).toInt())
    }
}
