package dev.eufyfix.core.direct

import dev.eufyfix.core.api.PtzPreset
import dev.eufyfix.core.api.PtzSettings
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PtzExtrasTest {
    private fun json(s: String): JsonElement = Json.parseToJsonElement(s)

    @Test fun presetPoints() {
        // As the S4 lists them (6034 notify `points`): ints or booleans for the flags, zoom from the save.
        val points = json(
            """[{"index":1,"enable":1,"isdefault":0,"zoom":3},{"index":0,"enable":true,"isdefault":true},
               {"id":2,"enable":0,"zoom":12},{"name":"no id"}]""",
        ) as kotlinx.serialization.json.JsonArray
        assertEquals(
            listOf(PtzPreset(0, true, true, 1), PtzPreset(1, true, false, 3), PtzPreset(2, false, false, 8)),
            Control.parsePresets(points),
        )
    }

    @Test fun settingsFromParams() {
        assertEquals(PtzSettings(), Control.ptzSettings(emptyMap()))
        val s = Control.ptzSettings(mapOf(6015 to "3", 6016 to "1", 6474 to "0", 6031 to "\"1\"", 6093 to "true", 6094 to "60"))
        assertEquals(PtzSettings(speed = 3, tracking = true, linkage = false, autoCruise = true, defaultAngle = true, idleSeconds = 60), s)
        // Out-of-range or unreadable values count as not reported.
        assertNull(Control.ptzSettings(mapOf(6015 to "9")).speed)
        assertNull(Control.ptzSettings(mapOf(6016 to "on?")).tracking)
    }

    @Test fun presetPicture() {
        val jpeg = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xD9.toByte())
        val b64 = java.util.Base64.getEncoder().encodeToString(jpeg)
        assertArrayEquals(jpeg, Control.pictureOf(json("""{"index":"1","data":"$b64"}"""))!!.jpeg)
        // As the HomeBase sends it: the URL-safe alphabet ("/9j/" as "_9j_").
        val url = java.util.Base64.getUrlEncoder().encodeToString(jpeg)
        assertArrayEquals(jpeg, Control.pictureOf(json("""{"index":1,"data":"$url"}"""))!!.jpeg)
        assertNull(Control.pictureOf(json("""{"index":1,"data":""}""")))
        assertNull(Control.pictureOf(json("""{"index":1}""")))
    }
}
