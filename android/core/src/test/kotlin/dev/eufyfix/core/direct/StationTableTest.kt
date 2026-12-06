package dev.eufyfix.core.direct

import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

class StationTableTest {
    private fun b64(s: String) = Base64.getEncoder().encodeToString(s.toByteArray())

    private val aiJson = "{\"ai_detect_type\":3,\"ai_switch\":1,\"list\":[]}"
    private val zones = "[{\"id\":1}]"

    /** A made-up 1103 payload in the station's shape (no real serials or values). */
    private val synthetic = """
        {"params":[
            {"dev_type":6,"param_type":1249,"param_value":"60"},
            {"dev_type":6,"param_type":1298,"param_value":"196623"},
            {"dev_type":6,"param_type":1271,"param_value":""},
            {"dev_type":1,"param_type":1249,"param_value":"120"},
            {"dev_type":255,"param_type":1176,"param_value":3},
            {"dev_type":"x","param_type":1,"param_value":"skipped"}
         ],
         "db_bypass_str":[
            {"channel":6,"device_sn":"T0000P0000000000","param_type":6257,"param_value":"${b64("1")}"},
            {"channel":6,"device_sn":"T0000P0000000000","param_type":9269,"param_value":"${b64(b64(aiJson))}"},
            {"channel":6,"device_sn":"T0000P0000000000","param_type":6275,"param_value":"${b64(zones)}"}
         ],
         "main_sw_version":"0.0.0.0"}
    """.trimIndent()

    @Test fun parsesASyntheticTable() {
        val t = StationTable.parse(Json.parseToJsonElement(synthetic))!!
        val s4 = t.of(6)
        assertEquals("60", s4[1249])
        assertEquals("196623", s4[1298])
        assertEquals("", s4[1271])
        assertEquals("1", s4[6257])
        assertEquals("""{"ai_detect_type":3,"ai_switch":1,"list":[]}""", s4[9269])
        assertEquals("""[{"id":1}]""", s4[6275])
        assertEquals("120", t.of(1)[1249])
        assertEquals("3", t.of(255)[1176])
        assertTrue(t.of(2).isEmpty())
        assertNull(StationTable.parse(Json.parseToJsonElement("""{"cmd":1103}""")))
    }

    @Test fun bypassValuesDecodeOnceUnlessJson() {
        // "MTIzNA==" is "1234", itself valid base64: not decoded a second time.
        assertEquals("1234", StationTable.decodeBypass(b64("1234")))
        assertEquals("""{"a":1}""", StationTable.decodeBypass("""{"a":1}"""))
        assertEquals("", StationTable.decodeBypass(""))
    }

    @Test fun tablesKeepConfirmedWrites() {
        val tables = StationTables()
        val next = tables.next("HB")
        tables.put("HB", StationTable.parse(Json.parseToJsonElement("""{"params":[{"dev_type":6,"param_type":1249,"param_value":"60"}]}"""))!!)
        assertTrue(next.isCompleted)
        tables.update("HB", 6, 1249, "120")
        assertEquals("120", tables["HB"]!!.of(6)[1249])
        tables.update("other", 6, 1249, "120")
        assertNull(tables["other"])
    }
}
