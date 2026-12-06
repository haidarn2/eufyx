package dev.eufyfix.core.direct

import dev.eufyfix.core.api.HomeTime
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import java.time.Instant
import java.time.ZoneId
import java.time.ZoneOffset

class HomeTimeTest {
    private val toronto = ZoneId.of("America/Toronto")

    @Test fun easternRulesMatchToronto() {
        // The account's HomeBase: "EST5EDT,M3.2.0,M11.1.0|1.1203".
        val r = HomeTime.rulesOf("EST5EDT,M3.2.0,M11.1.0|1.1203")!!
        for (iso in listOf("2026-01-15T12:00:00Z", "2026-03-08T06:59:00Z", "2026-03-08T07:01:00Z", "2026-07-01T12:00:00Z",
            "2026-11-01T05:59:00Z", "2026-11-01T06:01:00Z", "2027-03-14T07:01:00Z", "2027-11-07T05:59:00Z")) {
            val t = Instant.parse(iso)
            assertEquals(iso, toronto.rules.getOffset(t), r.getOffset(t))
        }
    }

    @Test fun zoneOfFindsSameRules() {
        val z = HomeTime.zoneOf("EST5EDT,M3.2.0,M11.1.0|1.1203")!!
        val t = Instant.parse("2026-07-01T12:00:00Z")
        assertEquals(ZoneOffset.ofHours(-4), z.rules.getOffset(t))
        assertEquals(ZoneOffset.ofHours(-5), z.rules.getOffset(Instant.parse("2026-12-06T12:00:00Z")))
    }

    @Test fun otherForms() {
        assertEquals(ZoneOffset.ofHours(8), HomeTime.zoneOf("CST-8")!!.rules.getOffset(Instant.EPOCH))
        assertEquals(ZoneOffset.ofHours(3), HomeTime.zoneOf("<+03>-3")!!.rules.getOffset(Instant.EPOCH))
        // Central Europe: last Sunday of March / October, at 02:00 and 03:00.
        val cet = HomeTime.rulesOf("CET-1CEST,M3.5.0,M10.5.0/3")!!
        val paris = ZoneId.of("Europe/Paris").rules
        for (iso in listOf("2026-03-29T00:59:00Z", "2026-03-29T01:01:00Z", "2026-10-25T00:59:00Z", "2026-10-25T01:01:00Z")) {
            val t = Instant.parse(iso)
            assertEquals(iso, paris.getOffset(t), cet.getOffset(t))
        }
        assertNotNull(HomeTime.zoneOf("AEST-10AEDT,M10.1.0,M4.1.0/3"))
        assertNull(HomeTime.zoneOf("garbage"))
        assertNull(HomeTime.zoneOf(""))
    }
}
