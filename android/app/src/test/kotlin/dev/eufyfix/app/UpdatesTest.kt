package dev.eufyfix.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdatesTest {
    @Test fun newerVersions() {
        assertTrue(Updates.isNewer("0.1.0", "0.1.1", null, 0, "x", 0))
        assertTrue(Updates.isNewer("0.1.9", "0.2.0", null, 0, "x", 0))
        assertTrue(Updates.isNewer("0.1", "0.1.1", null, 0, "x", 0))
        assertFalse(Updates.isNewer("0.2.0", "0.1.9", null, 0, "x", 0))
        assertFalse(Updates.isNewer("0.1.0", "0.1.0", null, 0, "x", 0))
    }

    @Test fun sameVersionRepublished() {
        // A different APK uploaded after this one was installed: newer.
        assertTrue(Updates.isNewer("0.1.0", "0.1.0", "aa", 1_000, "bb", 500_000))
        // The same APK (this is the release): not.
        assertFalse(Updates.isNewer("0.1.0", "0.1.0", "bb", 1_000, "bb", 500_000))
        // Installed after the release went up: not.
        assertFalse(Updates.isNewer("0.1.0", "0.1.0", "aa", 900_000, "bb", 500_000))
    }

    @Test fun checksums() {
        val s = "393cc8 *eufyx-0.1.0-android.apk\nABCDEF *eufyx-0.1.0-windows-x64.exe\n0e84  eufyx-0.1.0-web.zip\n"
        assertEquals("393cc8", Updates.checksumFor(s, "eufyx-0.1.0-android.apk"))
        assertEquals("0e84", Updates.checksumFor(s, "eufyx-0.1.0-web.zip"))
        assertNull(Updates.checksumFor(s, "nope"))
    }
}
