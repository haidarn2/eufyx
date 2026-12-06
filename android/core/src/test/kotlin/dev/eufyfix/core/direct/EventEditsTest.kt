package dev.eufyfix.core.direct

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Event favourite/delete payloads, the event row flags and the face roster (dummy rows, no real names). */
class EventEditsTest {
    @Test fun favouritePayload() {
        assertEquals(
            "{\"account_id\":\"acct\",\"cmd\":1306,\"mChannel\":255,\"mValue3\":0,\"payload\":{\"cmd\":10002," +
                "\"payload\":[{\"data\":[{\"field\":\"has_lock\",\"val\":\"1\"}],\"id\":20261205123456}],\"transaction\":\"42\"}}",
            EventEdits.favoriteEnvelope("acct", 20261205123456L, true, "42"),
        )
        assertTrue(EventEdits.favoriteEnvelope("acct", 7, false, "1").contains("\"val\":\"0\""))
    }

    @Test fun deletePayload() {
        assertEquals(
            "{\"payload\":[{\"id\":11,\"record_id\":11},{\"id\":12,\"record_id\":12}],\"table\":\"history_record_info\"}",
            jsonString(EventEdits.deletePayload(listOf(11L, 12L))),
        )
        // Never an empty list, never more than the cap, never a bad id.
        assertTrue(runCatching { EventEdits.deletePayload(emptyList()) }.isFailure)
        assertTrue(runCatching { EventEdits.deletePayload((1L..51L).toList()) }.isFailure)
        assertTrue(runCatching { EventEdits.deletePayload(listOf(0L)) }.isFailure)
    }

    @Test fun answerCodes() {
        assertEquals(0, EventEdits.answerCode(parseJsonOrNull("{\"cmd\":10002,\"mIntRet\":0,\"msg\":\"ok\"}")))
        assertEquals(-6006, EventEdits.answerCode(parseJsonOrNull("{\"mIntRet\":-6006}")))
        assertEquals(3, EventEdits.answerCode(parseJsonOrNull("{\"cmd\":10001,\"payload\":{\"ret\":3}}")))
        assertNull(EventEdits.answerCode(parseJsonOrNull("{\"cmd\":10001}")))
    }

    @Test fun rowFlags() {
        val row = parseJsonOrNull("{\"record_id\":20261205000001,\"has_lock\":1}")!!
        assertTrue(StationDb.isFavorite(row))
        assertEquals("20261205000001", StationDb.recordId(row))
        assertFalse(StationDb.isFavorite(parseJsonOrNull("{\"has_lock\":0}")!!))
        assertFalse(StationDb.isFavorite(parseJsonOrNull("{}")!!))
        assertEquals("5", StationDb.personIdOf(parseJsonOrNull("{\"person_id\":5}")!!))
        assertNull(StationDb.personIdOf(parseJsonOrNull("{\"person_id\":0}")!!))
        assertNull(StationDb.personIdOf(parseJsonOrNull("{\"person_id\":-1}")!!))
    }

    @Test fun roster() {
        val persons = parseJsonOrNull(
            "[{\"person_id\":1,\"name\":\"Bob\",\"update_time\":\"2026-11-01 10:00:00\"}," +
                "{\"person_id\":2,\"name\":\"Stranger3\",\"update_time\":\"2026-12-01 10:00:00\"}," +
                "{\"person_id\":3,\"name\":\"stranger4\",\"update_time\":\"2026-12-02 10:00:00\"}," +
                "{\"person_id\":4,\"name\":\"Al\",\"update_time\":\"2026-10-01 10:00:00\"}]",
        ).arr!!
        val faces = parseJsonOrNull(
            "[{\"person_id\":2,\"face_picture_content\":\"/zx/hdd_data1/face/a.jpg\",\"create_time\":\"2026-12-05 09:00:00\"}," +
                "{\"person_id\":2,\"face_picture_content\":\"/zx/hdd_data1/face/b.jpg\",\"create_time\":\"2026-12-05 11:00:00\"}," +
                "{\"person_id\":4,\"face_picture_content\":\"/zx/aidata/facepic/3/20260919183328_0_904_1789858500_790775_cor-1-2-3-4.jpg\",\"create_time\":\"2026-09-19 18:33:30\"}," +
                "{\"person_id\":1,\"face_picture_content\":\"../etc/x.jpg\",\"create_time\":\"2026-12-05 11:00:00\"}]",
        ).arr!!
        val people = Faces.people(persons, faces)
        assertEquals(listOf("4", "1", "2", "3"), people.map { it.id }) // named by name, then strangers newest first
        assertFalse(people[0].stranger)
        assertTrue(people[2].stranger)
        assertEquals("2026-12-05 11:00:00", people[2].lastSeen)
        assertEquals(2, people[2].faces)
        assertEquals(listOf("2026-12-05 11:00:00", "2026-12-05 09:00:00"), people[2].seenAt)
        assertEquals(listOf("2026-09-19 18:33:28"), people[0].seenAt) // from the file name
        val pics = Faces.pictures(faces)
        assertEquals("/zx/hdd_data1/face/b.jpg", pics["2"])
        assertNull(pics["1"]) // not a plain absolute path
        assertTrue(Faces.isStranger(null))
        assertTrue(Faces.isStranger("Stranger 12"))
        assertFalse(Faces.isStranger("Strangers Inc"))
    }
}
