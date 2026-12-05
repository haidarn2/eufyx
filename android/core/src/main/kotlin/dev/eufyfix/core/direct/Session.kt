package dev.eufyfix.core.direct

import kotlinx.serialization.json.JsonElement
import dev.eufyfix.core.api.SessionStore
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
    /**
     * The client kind the token was issued to (`model-type` header): eufy lets one account be signed in on two
     * phones, one tablet and one web portal at once, so this decides whose slot a sign-in takes. Sessions
     * without it (older ones, the Node server's) are PHONE.
     */
    val modelType: String = "PHONE",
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
            "modelType" to modelType,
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
                modelType = j["modelType"].str ?: "PHONE",
            )
        }
    }
}

/** A [SessionStore] on a file (the probe reads the Node server's .eufy-session.json this way, read-only if wanted). */
class FileSessionStore(private val file: File, private val readOnly: Boolean = false) : SessionStore {
    override fun load(): String? = try { file.readText() } catch (e: Exception) { null }

    override fun save(json: String) {
        if (readOnly) return
        val tmp = File(file.parentFile, file.name + ".tmp")
        tmp.writeText(json)
        if (!tmp.renameTo(file)) { file.writeText(json); tmp.delete() }
    }

    override fun clear() { if (!readOnly) file.delete() }
}

/** Keeps the session JSON in memory only. */
class MemorySessionStore(@Volatile private var json: String? = null) : SessionStore {
    override fun load() = json
    override fun save(json: String) { this.json = json }
    override fun clear() { json = null }
}

internal fun SessionStore.loadSession(): EufySession? = load()?.let { try { EufySession.fromJson(it) } catch (e: Exception) { null } }
internal fun SessionStore.saveSession(s: EufySession) = save(s.toJsonString())
