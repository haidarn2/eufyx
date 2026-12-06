package dev.eufyfix.core.api

import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.Month
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.zone.ZoneOffsetTransitionRule
import java.time.zone.ZoneRules

/**
 * The house's clock. Recordings are filed by the HomeBase's own wall-clock time (event rows, day folders, the time
 * burned into the picture), so days, "today" and times of day are the HomeBase's, whatever zone the phone is in
 * (away from home, viewing over the relay). Set from the HomeBase's `time_zone` once the device list is in; until
 * then, the phone's zone.
 */
object HomeTime {
    @Volatile var zone: ZoneId = ZoneId.systemDefault()
        private set

    fun today(): LocalDate = LocalDate.now(zone)
    fun now(): LocalDateTime = LocalDateTime.now(zone)

    /** Epoch second of the house's midnight starting `d`. */
    fun dayStart(d: LocalDate): Long = d.atStartOfDay(zone).toEpochSecond()

    /** Epoch second of a house wall-clock time (in a DST overlap, the first of the two). */
    fun epoch(t: LocalDateTime): Long = t.atZone(zone).toEpochSecond()

    fun date(epochSec: Long): LocalDate = Instant.ofEpochSecond(epochSec).atZone(zone).toLocalDate()

    /** The house's zone from a device list: a HomeBase's rule, else any device's. */
    fun setFrom(devices: List<Device>) {
        set(devices.firstOrNull { it.kind == DeviceKind.HOMEBASE && it.timeZone != null }?.timeZone ?: devices.firstNotNullOfOrNull { it.timeZone })
    }

    /** From the HomeBase's `time_zone` (e.g. "EST5EDT,M3.2.0,M11.1.0|1.1203"); unreadable or null keeps the current zone. */
    fun set(posix: String?) {
        zoneOf(posix)?.let { zone = it }
    }

    /**
     * A POSIX TZ rule as a [ZoneId]: the phone's own zone when its rules agree (the usual case, at home), else a
     * named zone with the same rules, else a fixed offset (no daylight saving, or rules no named zone has).
     */
    fun zoneOf(posix: String?): ZoneId? {
        val rules = rulesOf(posix ?: return null) ?: return null
        val samples = sampleInstants()
        fun same(z: ZoneId) = runCatching { samples.all { z.rules.getOffset(it) == rules.getOffset(it) } }.getOrDefault(false)
        val phone = ZoneId.systemDefault()
        if (same(phone)) return phone
        if (rules.isFixedOffset) return rules.getOffset(Instant.EPOCH)
        val ids = ZoneId.getAvailableZoneIds().sorted()
        // Prefer region names ("America/Toronto") over the legacy POSIX-style ones ("EST5EDT").
        for (id in ids.filter { '/' in it && !it.startsWith("Etc/") && !it.startsWith("SystemV/") } + ids) {
            val z = runCatching { ZoneId.of(id) }.getOrNull() ?: continue
            if (same(z)) return z
        }
        return rules.getStandardOffset(Instant.now())
    }

    /** Every 6 hours over this year and the next: enough to catch both transitions each year. */
    private fun sampleInstants(): List<Instant> {
        val start = LocalDate.now().withDayOfYear(1).atStartOfDay().toInstant(ZoneOffset.UTC)
        return (0 until 2 * 366 * 4).map { start.plusSeconds(it * 6L * 3600) }
    }

    /** Parse "STDoffset[DST[offset][,start[/time],end[/time]]]" (only the Mm.w.d rule form). */
    fun rulesOf(posix: String): ZoneRules? = runCatching {
        val p = Cursor(posix.substringBefore('|').trim())
        p.name() ?: return null
        val std = ZoneOffset.ofTotalSeconds(-(p.offset() ?: return null))
        if (p.atEnd()) return ZoneRules.of(std)
        p.name() ?: return null
        val dst = if (p.peek() != ',' && !p.atEnd()) ZoneOffset.ofTotalSeconds(-(p.offset() ?: return null)) else ZoneOffset.ofTotalSeconds(std.totalSeconds + 3600)
        if (p.atEnd()) return null // DST named but no rule: unknown dates
        p.expect(',')
        val (sm, sw, sd, st) = p.rule() ?: return null
        p.expect(',')
        val (em, ew, ed, et) = p.rule() ?: return null
        fun rule(m: Int, w: Int, d: Int, time: Int, before: ZoneOffset, after: ZoneOffset): ZoneOffsetTransitionRule {
            val dow = DayOfWeek.of(if (d == 0) 7 else d)
            val dom = if (w == 5) -1 else 1 + (w - 1) * 7
            val endOfDay = time == 86_400
            val lt = if (endOfDay) LocalTime.MIDNIGHT else LocalTime.ofSecondOfDay(time.coerceIn(0, 86_399).toLong())
            return ZoneOffsetTransitionRule.of(Month.of(m), dom, dow, lt, endOfDay, ZoneOffsetTransitionRule.TimeDefinition.WALL, std, before, after)
        }
        val last = listOf(rule(sm, sw, sd, st, std, dst), rule(em, ew, ed, et, dst, std))
        // One real year of transitions first: some java.time versions ignore the yearly rules without any.
        val seed = last.map { it.createTransition(2000) }.sortedBy { it.toEpochSecond() }
        ZoneRules.of(std, if (seed.first().offsetBefore == std) std else dst, emptyList(), seed, last)
    }.getOrNull()

    private class Cursor(val s: String) {
        var i = 0
        fun atEnd() = i >= s.length
        fun peek() = s.getOrNull(i)
        fun expect(c: Char) { require(peek() == c) { "expected $c at $i" }; i++ }

        /** "EST" or "<+03>". */
        fun name(): String? {
            if (peek() == '<') { val e = s.indexOf('>', i); if (e < 0) return null; return s.substring(i + 1, e).also { i = e + 1 } }
            val st = i
            while (!atEnd() && s[i].isLetter()) i++
            return if (i - st >= 3) s.substring(st, i) else null
        }

        /** [+-]hh[:mm[:ss]] in seconds (POSIX sign: positive is west of Greenwich). */
        fun offset(): Int? {
            var sign = 1
            if (peek() == '+') i++ else if (peek() == '-') { sign = -1; i++ }
            val parts = ArrayList<Int>()
            while (parts.size < 3) {
                val st = i
                while (!atEnd() && s[i].isDigit()) i++
                if (st == i) return if (parts.isEmpty()) null else break
                parts += s.substring(st, i).toInt()
                if (peek() == ':') i++ else break
            }
            return sign * (parts[0] * 3600 + (parts.getOrElse(1) { 0 }) * 60 + parts.getOrElse(2) { 0 })
        }

        /** "Mm.w.d[/time]" → (month, week 1..5, weekday 0=Sunday, seconds into the day; default 02:00). */
        fun rule(): List<Int>? {
            if (peek() != 'M') return null
            i++
            val nums = ArrayList<Int>()
            repeat(3) { k ->
                val st = i
                while (!atEnd() && s[i].isDigit()) i++
                if (st == i) return null
                nums += s.substring(st, i).toInt()
                if (k < 2) expect('.')
            }
            val time = if (peek() == '/') { i++; offset() ?: return null } else 7_200
            return nums + time
        }
    }
}
