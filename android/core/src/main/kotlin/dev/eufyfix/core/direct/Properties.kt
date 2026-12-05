package dev.eufyfix.core.direct

import java.util.Base64

internal enum class ParamType { BOOL, NUMBER, STRING }

/** Value decoders of the SDK's capability members that are not a plain type coercion. */
internal enum class Decode { NONE, NIGHT_VISION, CHARGING, POWER_SOURCE, LOCKED, RADAR_WD }

internal data class ParamDef(val name: String, val type: ParamType, val encoding: String?)
internal data class Alias(val paramType: Int, val invert: Boolean)
internal data class PropSpec(
    val name: String,
    val paramType: Int,
    val type: ParamType,
    val invert: Boolean,
    val aliases: List<Alias>,
    val decode: Decode,
    val raw: Boolean,
    val writable: Boolean,
)

internal class ModelSpecs(val codec: String, val capabilities: Set<String>, val withheld: Set<Int>, val specs: List<PropSpec>) {
    /** param id → (spec, inversion) for the primary param and every read alias; first claim wins (SDK `resolveInto`). */
    val byParam: Map<Int, Pair<PropSpec, Boolean>> = LinkedHashMap<Int, Pair<PropSpec, Boolean>>().also { m ->
        for (p in specs) {
            m.putIfAbsent(p.paramType, p to p.invert)
            for (a in p.aliases) m.putIfAbsent(a.paramType, p to a.invert)
        }
    }
}

/**
 * Raw cloud params (`param_type` → `param_value` string) → named primitive properties, exactly as the SDK's
 * `Device.applyParams` + the web server's `primitiveProps` produce them (index.js ~14961, server.mjs 145).
 */
internal object Properties {
    private val BOOL_WIRE = setOf("0", "1", "true", "false")

    fun specsFor(model: String?): ModelSpecs? = model?.trim()?.uppercase()?.let { ParamTables.models[it] }

    fun resolve(model: String?, params: Map<Int, String>): Map<String, Any?> {
        val specs = specsFor(model)
        val out = LinkedHashMap<String, Any?>()
        for (pt in params.keys.sorted()) { // JS iterates integer keys ascending
            val raw = params.getValue(pt)
            val hit = specs?.byParam?.get(pt)
            val def = if (specs?.withheld?.contains(pt) == true) null else ParamTables.dictionary[pt]
            val name = hit?.first?.name ?: def?.name ?: continue // unknown_<pt>: skipped by primitiveProps
            val value: Any? = when {
                def?.encoding != null -> decodeEncoded(raw, def.encoding)
                hit != null -> coerce(hit.first, raw, hit.second)
                else -> coerceByType(def!!.type, raw)
            }
            if (value == null || value is String || value is Number || value is Boolean) out[name] = value
            else out.remove(name) // a structured value replaced an earlier primitive under the same name
        }
        return out
    }

    private fun decodeEncoded(raw: String, encoding: String): Any? = try {
        val s = if (encoding == "base64+json") String(Base64.getDecoder().decode(raw)) else raw
        JSON.parseToJsonElement(s).toPlain()
    } catch (e: Exception) {
        raw
    }

    fun jsNumber(raw: String): Double? {
        val t = raw.trim()
        if (t.isEmpty()) return 0.0 // Number("") === 0
        if (t == "true") return null
        return t.toDoubleOrNull()?.takeIf { it.isFinite() }
    }

    fun num(d: Double): Number = if (d == Math.rint(d) && kotlin.math.abs(d) < 9e15) {
        val l = d.toLong(); if (l in Int.MIN_VALUE..Int.MAX_VALUE) l.toInt() else l
    } else d

    fun coerceByType(type: ParamType, raw: String): Any = when (type) {
        ParamType.BOOL -> raw == "1" || raw == "true"
        ParamType.NUMBER -> jsNumber(raw)?.let(::num) ?: raw
        ParamType.STRING -> raw
    }

    private fun coerce(spec: PropSpec, raw: String, invert: Boolean): Any? {
        when (spec.decode) {
            Decode.NIGHT_VISION -> return if (raw == "true") 1 else if (raw == "false") 0 else (raw.trim().toDoubleOrNull()?.let(::num) ?: Double.NaN)
            Decode.CHARGING -> return jsNumber(raw).let { it != 0.0 && it != 2.0 }
            Decode.POWER_SOURCE -> {
                if (raw.trim().startsWith("{")) return parseJsonOrNull(raw)?.get("power_source").double?.let(::num) ?: raw
                return jsNumber(raw)?.let(::num) ?: raw
            }
            Decode.LOCKED -> return raw.trim() == "4"
            Decode.RADAR_WD -> {
                if (raw.isEmpty()) return null
                val s = raw.trim()
                if (s.startsWith("{")) return parseJsonOrNull(s)?.get("radar_wd_switch")?.let { v -> v.bool ?: (v.double?.let { it != 0.0 }) ?: (v.str == "1" || v.str == "true") }
                return s == "1" || s == "true"
            }
            Decode.NONE -> {}
        }
        if (spec.raw && spec.type == ParamType.BOOL && raw !in BOOL_WIRE) return raw
        val v = coerceByType(spec.type, raw)
        return if (spec.type == ParamType.BOOL && invert) !(v as Boolean) else v
    }

    /** "camera" | "station" | "lock" | … for a model; null when the model is unknown to the tables. */
    fun codecOf(model: String?): String? = specsFor(model)?.codec
}
