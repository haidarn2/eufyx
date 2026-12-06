package dev.eufyfix.app.push

import android.content.Context
import org.json.JSONObject
import java.io.File

/**
 * The HomeBases' face rosters (person id -> name), saved by the app when it's open and read by the notification
 * service, which has no HomeBase connection of its own. Kept in the app's private storage.
 */
object People {
    private fun file(c: Context) = File(c.filesDir, "people.json")

    @Volatile private var cache: Pair<Long, Map<String, String>>? = null

    fun save(c: Context, people: Map<String, String>) {
        val f = file(c)
        val tmp = File(f.parentFile, f.name + ".tmp")
        tmp.writeText(JSONObject(people as Map<*, *>).toString())
        tmp.renameTo(f)
        cache = null
    }

    fun name(c: Context, personId: String?): String? {
        if (personId.isNullOrEmpty()) return null
        val f = file(c)
        val hit = cache?.takeIf { it.first == f.lastModified() } ?: runCatching {
            val j = JSONObject(f.readText())
            f.lastModified() to j.keys().asSequence().associateWith { j.getString(it) }
        }.getOrNull()?.also { cache = it } ?: return null
        return hit.second[personId]
    }

    /** eufy names faces it doesn't know "stranger" plus a number. */
    fun isStranger(name: String) = Regex("^stranger\\d*$", RegexOption.IGNORE_CASE).matches(name.trim())
}
