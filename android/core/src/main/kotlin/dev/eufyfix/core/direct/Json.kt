package dev.eufyfix.core.direct

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.longOrNull

// kotlinx-serialization tree helpers (no compiler plugin in this module).

internal val JSON = Json { ignoreUnknownKeys = true; isLenient = true }

/** Kotlin value → JSON: Map (insertion order kept), List/Array, String, Number (whole doubles as integers), Boolean, null. */
internal fun toJson(v: Any?): JsonElement = when (v) {
    null -> JsonNull
    is JsonElement -> v
    is String -> JsonPrimitive(v)
    is Boolean -> JsonPrimitive(v)
    is Int, is Long, is Short, is Byte -> JsonPrimitive(v as Number)
    is Double -> if (v.isFinite() && v == Math.rint(v) && kotlin.math.abs(v) < 1e15) JsonPrimitive(v.toLong()) else JsonPrimitive(v)
    is Float -> toJson(v.toDouble())
    is Number -> JsonPrimitive(v)
    is Map<*, *> -> JsonObject(v.entries.associate { (k, x) -> k.toString() to toJson(x) })
    is Iterable<*> -> JsonArray(v.map { toJson(it) })
    is Array<*> -> JsonArray(v.map { toJson(it) })
    else -> JsonPrimitive(v.toString())
}

internal fun jsonString(v: Any?): String = toJson(v).toString()

internal fun parseJsonOrNull(s: String): JsonElement? = try {
    JSON.parseToJsonElement(s)
} catch (e: Exception) {
    null
}

internal val JsonElement?.obj: JsonObject? get() = this as? JsonObject
internal val JsonElement?.arr: JsonArray? get() = this as? JsonArray
internal operator fun JsonElement?.get(key: String): JsonElement? = (this as? JsonObject)?.get(key)
internal val JsonElement?.str: String?
    get() = (this as? JsonPrimitive)?.let { if (it is JsonNull) null else it.contentOrNull }
internal val JsonElement?.long: Long?
    get() = (this as? JsonPrimitive)?.let { it.longOrNull ?: it.doubleOrNull?.toLong() ?: it.contentOrNull?.trim()?.toDoubleOrNull()?.toLong() }
internal val JsonElement?.int: Int? get() = long?.toInt()
internal val JsonElement?.double: Double? get() = (this as? JsonPrimitive)?.let { it.doubleOrNull ?: it.contentOrNull?.toDoubleOrNull() }
internal val JsonElement?.bool: Boolean? get() = (this as? JsonPrimitive)?.booleanOrNull

/** JSON → plain Kotlin (Map/List/String/Long/Double/Boolean/null). */
internal fun JsonElement.toPlain(): Any? = when (this) {
    is JsonNull -> null
    is JsonObject -> mapValues { it.value.toPlain() }
    is JsonArray -> map { it.toPlain() }
    is JsonPrimitive -> if (isString) content else booleanOrNull ?: longOrNull ?: doubleOrNull ?: content
}
