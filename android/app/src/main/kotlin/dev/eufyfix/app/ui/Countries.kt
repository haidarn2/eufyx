package dev.eufyfix.app.ui

import android.content.Context
import android.telephony.TelephonyManager
import java.text.Collator
import java.text.Normalizer
import java.util.Locale

/** A country for the sign-in picker: `code` is the upper-case ISO 3166-1 alpha-2 code eufy's login takes. */
data class Country(val code: String, val name: String, val englishName: String) {
    val flag: String = Countries.flag(code)
}

/** Where the sign-in screen's starting country came from. */
enum class CountrySource { LAST_USED, SIM, NETWORK, LOCALE, DEFAULT }

/** The ISO country list, localized names and flags, search, and a best guess at the user's country. */
object Countries {
    private val codes: Set<String> = Locale.getISOCountries().toSet()

    /** Other names people type for a country (all lower case, accents removed). */
    private val aliases = mapOf(
        "GB" to listOf("uk", "united kingdom", "great britain", "britain", "england", "scotland", "wales", "northern ireland"),
        "US" to listOf("usa", "america", "united states of america"),
        "AE" to listOf("uae", "emirates", "dubai"),
        "KR" to listOf("korea", "south korea"),
        "NL" to listOf("holland"),
        "CZ" to listOf("czech republic"),
        "TR" to listOf("turkey"),
        "RU" to listOf("russia"),
        "VN" to listOf("vietnam"),
        "TW" to listOf("taiwan"),
        "HK" to listOf("hong kong"),
        "CH" to listOf("swiss"),
    )

    private var cacheTag: String? = null
    private var cache: List<Country> = emptyList()

    fun isValid(code: String?): Boolean = code != null && code.length == 2 && code.uppercase(Locale.ROOT) in codes

    /** The flag emoji for an ISO code: the two letters as regional-indicator symbols. */
    fun flag(code: String): String {
        val cc = code.uppercase(Locale.ROOT)
        if (cc.length != 2 || !cc.all { it in 'A'..'Z' }) return "🏳️" // white flag
        return cc.map { String(Character.toChars(0x1F1E6 + (it - 'A'))) }.joinToString("")
    }

    /** Every country, named in [locale] and sorted the way that language sorts. */
    fun all(locale: Locale = Locale.getDefault()): List<Country> = synchronized(this) {
        val tag = locale.toLanguageTag()
        if (tag != cacheTag) {
            val collator = Collator.getInstance(locale).apply { strength = Collator.PRIMARY }
            cache = codes.map { cc ->
                val l = Locale.Builder().setRegion(cc).build()
                Country(cc, l.getDisplayCountry(locale).ifBlank { cc }, l.getDisplayCountry(Locale.ENGLISH).ifBlank { cc })
            }.sortedWith { a, b -> collator.compare(a.name, b.name) }
            cacheTag = tag
        }
        cache
    }

    fun find(code: String, locale: Locale = Locale.getDefault()): Country? {
        val cc = code.uppercase(Locale.ROOT)
        return all(locale).firstOrNull { it.code == cc }
    }

    /**
     * Countries matching [query], best first: the exact code (or another name, e.g. "uk"), then names (or other names) that start with it, then
     * names with a word starting with it, then names containing it. Case and accents don't matter.
     */
    fun search(query: String, locale: Locale = Locale.getDefault()): List<Country> {
        val q = fold(query.trim())
        if (q.isEmpty()) return all(locale)
        return all(locale).mapNotNull { c ->
            val names = listOf(fold(c.name), fold(c.englishName)) + aliases[c.code].orEmpty()
            val rank = when {
                c.code.equals(q, ignoreCase = true) || aliases[c.code].orEmpty().contains(q) -> 0
                names.any { it.startsWith(q) } -> 1
                names.any { n -> n.split(' ', '-', '(', ',').any { it.startsWith(q) } } -> 2
                names.any { it.contains(q) } -> 3
                else -> return@mapNotNull null
            }
            rank to c
        }.sortedBy { it.first }.map { it.second }
    }

    private fun fold(s: String): String =
        Normalizer.normalize(s, Normalizer.Form.NFD).replace(Regex("\\p{Mn}+"), "").lowercase(Locale.ROOT)

    /**
     * Guesses at where the user is, best first: the SIM's country, the mobile network's, then the device locales'
     * regions. (No permission needed for any of these.) Can be empty (Wi-Fi-only tablet with a region-less locale).
     */
    fun candidates(context: Context): List<Pair<String, CountrySource>> {
        val out = LinkedHashMap<String, CountrySource>()
        fun add(code: String?, src: CountrySource) {
            val cc = code?.uppercase(Locale.ROOT) ?: return
            if (isValid(cc) && cc !in out) out[cc] = src
        }
        val tm = runCatching { context.getSystemService(TelephonyManager::class.java) }.getOrNull()
        add(runCatching { tm?.simCountryIso }.getOrNull(), CountrySource.SIM)
        // The network's country: meaningless on CDMA phones, but those are rare now.
        add(runCatching { tm?.networkCountryIso }.getOrNull(), CountrySource.NETWORK)
        val locales = context.resources.configuration.locales
        for (i in 0 until locales.size()) add(locales[i].country, CountrySource.LOCALE)
        add(Locale.getDefault().country, CountrySource.LOCALE)
        return out.toList()
    }

    /** The best guess at the user's country (see [candidates]), else the US. */
    fun detect(context: Context): Pair<String, CountrySource> = candidates(context).firstOrNull() ?: ("US" to CountrySource.DEFAULT)
}
