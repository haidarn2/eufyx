package dev.eufyfix.app.ui

import java.time.LocalDate
import java.time.format.DateTimeFormatter
import java.util.Locale

/** 12-hour clock for seconds since midnight: "5:53 AM", or "5:53:08 AM" with seconds. */
fun clock12(sec: Int, seconds: Boolean = false): String {
    val s = ((sec % 86400) + 86400) % 86400
    val h = s / 3600
    val m = (s / 60) % 60
    val h12 = if (h % 12 == 0) 12 else h % 12
    val ap = if (h < 12) "AM" else "PM"
    return if (seconds) String.format(Locale.US, "%d:%02d:%02d %s", h12, m, s % 60, ap) else String.format(Locale.US, "%d:%02d %s", h12, m, ap)
}

fun dayLabel(day: LocalDate): String {
    val today = dev.eufyfix.core.api.HomeTime.today()
    return when (day) {
        today -> "Today"
        today.minusDays(1) -> "Yesterday"
        else -> day.format(DateTimeFormatter.ofPattern("EEE, MMM d", Locale.getDefault()))
    }
}

/** "2026-12-05 05:53:48" → "today, 5:53 AM" / "yesterday, 4:20 PM" / "Nov 30, 10:49 AM". */
fun whenLabel(stamp: String?): String {
    if (stamp == null || stamp.length < 16) return ""
    val day = runCatching { LocalDate.parse(stamp.substring(0, 10)) }.getOrNull() ?: return ""
    val sec = stamp.substring(11, 13).toInt() * 3600 + stamp.substring(14, 16).toInt() * 60
    val t = clock12(sec)
    val today = dev.eufyfix.core.api.HomeTime.today()
    return when (day) {
        today -> "today, $t"
        today.minusDays(1) -> "yesterday, $t"
        else -> "${day.format(DateTimeFormatter.ofPattern("MMM d", Locale.getDefault()))}, $t"
    }
}

val EVENT_LABEL = mapOf("person" to "Person", "vehicle" to "Vehicle", "pet" to "Pet", "motion" to "Motion")

/** "1 event", "6 events". */
fun plural(n: Int, word: String) = "$n $word${if (n == 1) "" else "s"}"
