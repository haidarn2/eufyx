package dev.eufyfix.core.direct

import kotlinx.serialization.json.JsonElement
import java.io.File

/**
 * A cached eufy cloud session: the auth token plus the ECDH session key it is bound to, and the device identity
 * (openudid etc.) the token was issued for. Same fields and meaning as the SDK's persisted session
 * (`MegaHttpClient.persist`), so the file the Node server writes (`.eufy-session.json`) can be resumed as is.
 *
 * Contains secrets: never log it (see [toString]).
 */
data class EufySession(
    val userId: String,
    val accountUserId: String,
    val authToken: String,
    val geoKey: String?,
    val region: String,
    val countryCode: String,
    val estimatedDomain: String,
    val openudid: String,
    val phoneModel: String,
    val mediaUserAgent: String?,
    val shareKey: String,
    val keyIdent: String,
    /** Unix seconds; 0 = unknown. */
    val tokenExpiresAt: Long,
    val savedAt: Long = System.currentTimeMillis(),
) {
    /** The SDK's `isSessionValid` (5-minute skew). */
    fun isUsable(nowMs: Long = System.currentTimeMillis(), skewSec: Long = 300): Boolean {
        if (authToken.isEmpty() || shareKey.isEmpty() || keyIdent.isEmpty() || accountUserId.isEmpty()) return false
        return tokenExpiresAt <= 0 || nowMs / 1000 < tokenExpiresAt - skewSec
    }

    fun toJsonString(): String = jsonString(
        linkedMapOf(
            "userId" to userId, "accountUserId" to accountUserId, "authToken" to authToken, "geoKey" to geoKey,
            "region" to region, "countryCode" to countryCode, "estimatedDomain" to estimatedDomain,
            "openudid" to openudid, "phoneModel" to phoneModel, "mediaUserAgent" to mediaUserAgent,
            "shareKey" to shareKey, "keyIdent" to keyIdent, "tokenExpiresAt" to tokenExpiresAt, "savedAt" to savedAt,
        ),
    )

    override fun toString(): String = "EufySession(region=$region, country=$countryCode, expires=$tokenExpiresAt, token=${mask(authToken)})"

    companion object {
        fun fromJson(text: String): EufySession {
            val j: JsonElement = JSON.parseToJsonElement(text)
            fun s(k: String) = j[k].str ?: ""
            return EufySession(
                userId = s("userId"),
                accountUserId = j["accountUserId"].str ?: s("userId"),
                authToken = s("authToken"),
                geoKey = j["geoKey"].str,
                region = j["region"].str ?: "us-pr",
                countryCode = j["countryCode"].str ?: "US",
                estimatedDomain = s("estimatedDomain"),
                openudid = s("openudid"),
                phoneModel = s("phoneModel"),
                mediaUserAgent = j["mediaUserAgent"].str,
                shareKey = s("shareKey"),
                keyIdent = s("keyIdent"),
                tokenExpiresAt = j["tokenExpiresAt"].long ?: 0,
                savedAt = j["savedAt"].long ?: 0,
            )
        }
    }
}

/** Where a session is kept. The app implements it on its private storage; the probe uses a file. */
interface SessionStore {
    fun load(): EufySession?
    fun save(session: EufySession)
    fun clear()
}

class FileSessionStore(private val file: File) : SessionStore {
    override fun load(): EufySession? = try {
        EufySession.fromJson(file.readText())
    } catch (e: Exception) {
        null
    }

    override fun save(session: EufySession) {
        val tmp = File(file.parentFile, file.name + ".tmp")
        tmp.writeText(session.toJsonString())
        if (!tmp.renameTo(file)) {
            file.writeText(session.toJsonString()); tmp.delete()
        }
    }

    override fun clear() {
        file.delete()
    }
}

/** Keeps the session in memory only (e.g. resuming a session the app was handed, without writing it back). */
class MemorySessionStore(private var s: EufySession? = null) : SessionStore {
    override fun load() = s
    override fun save(session: EufySession) {
        s = session
    }

    override fun clear() {
        s = null
    }
}
