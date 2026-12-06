package dev.eufyfix.core.direct

import dev.eufyfix.core.api.SessionStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.RequestBody.Companion.toRequestBody
import java.util.Base64
import java.util.concurrent.TimeUnit

class EufyCloudException(message: String, val code: Int? = null, val status: Int? = null) : Exception(message)

/** The token was rejected (expired, or replaced by another login). A new password login is needed. */
class SessionExpiredException(message: String) : Exception(message)

/** Result of a password login step (implemented, but the backend never runs it on its own). */
sealed interface LoginResult {
    data class Ok(val session: EufySession) : LoginResult
    data class Captcha(val captchaId: String, val imageDataUrl: String?, val retry: Boolean) : LoginResult
    data object TwoFactor : LoginResult
}

/**
 * The eufy "mega" cloud: ECDH-keyed, signed and AES-encrypted JSON POSTs. A port of the SDK's `MegaHttpClient`
 * (index.js ~1519–2640): headers, `postSigned` (body encryption, signature, content-type fallback, one key
 * re-exchange on "identity error" 4404), the device list (`house/get_house_list` + `house/get_devs_list`) and the
 * cipher keys (`/v3/app/cipher/get_ciphers` on the eufylife security host, its own key exchange).
 */
class EufyCloud(
    private val store: SessionStore,
    private val log: (String) -> Unit = {},
    http: OkHttpClient? = null,
) {
    private val http = http ?: OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS).readTimeout(20, TimeUnit.SECONDS).callTimeout(25, TimeUnit.SECONDS).build()

    @Volatile private var held: EufySession? = store.loadSession()

    /** The session in use; re-read from the store while none is held (e.g. after a sign-in elsewhere). */
    var session: EufySession?
        get() = held ?: store.loadSession()?.also { s -> held = s; synchronized(lock) { megaKey = KeyEntry(s.keyIdent, s.shareKey) } }
        private set(v) { held = v }

    /** Forget the session (sign-out); the store is cleared too. */
    fun clearSession() {
        held = null
        synchronized(lock) { megaKey = null; hostKeys.clear() }
        store.clear()
    }

    private class KeyEntry(val keyIdent: String, val shareKey: String, val createdAt: Long = System.currentTimeMillis())

    private var megaKey: KeyEntry? = held?.let { KeyEntry(it.keyIdent, it.shareKey) }
    private val hostKeys = HashMap<String, KeyEntry>()
    private val contentTypeByHost = HashMap<String, String>()
    private val lock = Any()

    val loggedIn: Boolean get() = session?.isUsable() == true

    private fun requireSession(): EufySession = session ?: throw SessionExpiredException("no eufy session (log in first)")

    private fun region() = session?.region ?: "us-pr"

    private fun baseHeaders(s: EufySession?, country: String = s?.countryCode ?: "US"): Map<String, String> {
        val v = APP_VERSION
        val model = s?.phoneModel ?: "SM-S918B"
        return linkedMapOf(
            "app-name" to "eufy_mega", "app-version" to v, "app_version" to v,
            "os-type" to "android", "os_type" to "android", "os-version" to "36", "os_version" to "36",
            "phone-model" to model, "phone_model" to model, "model-type" to (s?.modelType ?: "PHONE"),
            "country" to country, "ab_code" to country, "openudid" to (s?.openudid ?: ""),
            "language" to "en", "test-flag" to "false", "user-agent" to "ktor-client",
            "accept" to "application/json", "accept-charset" to "UTF-8",
        )
    }

    private fun authHeaders(s: EufySession): Map<String, String> = mapOf(
        "x-auth-token" to s.authToken,
        "authorization" to s.authToken,
        "gtoken" to Crypto.md5Hex(s.accountUserId.ifEmpty { s.userId }),
    )

    private class HttpReply(val status: Int, val json: JsonElement?, val text: String)

    private fun httpPost(url: String, body: String, headers: Map<String, String>, contentType: String): HttpReply {
        val req = Request.Builder().url(url).post(body.toRequestBody(contentType.toMediaType())).apply {
            for ((k, v) in headers) if (!k.equals("content-type", true)) header(k, v)
        }.build()
        http.newCall(req).execute().use { res ->
            val text = res.body.string()
            return HttpReply(res.code, if (text.isEmpty()) null else parseJsonOrNull(text), text)
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Key exchange

    private fun exchangeKey(host: String, eufylife: Boolean): KeyEntry {
        val localKeyHex = if (eufylife) EUFYLIFE_LOCAL_KEY_HEX else EUFY_MEGA_LOCAL_KEY_HEX
        val localKey = localKeyHex.unhex()
        val ec = Crypto.generateEc()
        val iv = Crypto.randomBytes(16)
        val encPub = Base64.getEncoder().encodeToString(iv + Crypto.aesCbcEncrypt(localKey, iv, ec.publicUncompressed.hex().toByteArray()))
        val ts = (System.currentTimeMillis() / 1000).toString()
        val once = Crypto.randomBytes(16).hex()
        val keyIdent = Crypto.randomBytes(16).hex()
        val sig = Crypto.hmacSha256(localKeyHex.toByteArray(), "$ts+$once+$encPub".toByteArray()).hex()
        val s = session
        val headers = LinkedHashMap(baseHeaders(s))
        headers += mapOf(
            "x-encryption-info" to "algo_ecdh", "x-replay-info" to "replay", "x-key-ident" to keyIdent,
            "x-request-ts" to ts, "x-request-once" to once, "x-signature" to sig,
        )
        if (s != null) headers += authHeaders(s)
        val path = if (eufylife) "/v3/openapi/oauth/key/exchange" else "/openapi/oauth/key/exchange"
        val res = httpPost("https://$host$path", jsonString(mapOf("client_public_key" to encPub)), headers, "application/json")
        val spk = res.json["data"]["server_public_key"].str
        if (res.status != 200 || res.json["code"].int != 0 || spk == null)
            throw EufyCloudException("key/exchange failed (${res.status}/${res.json["code"].int}): ${res.json["msg"].str}", res.json["code"].int, res.status)
        val blob = Base64.getDecoder().decode(spk)
        val serverPubHex = String(Crypto.aesCbcDecrypt(localKey, blob.copyOfRange(0, 16), blob, 16, blob.size - 16))
        val shared = Crypto.ecdh(ec.privateKey, Crypto.ecPublic(serverPubHex.unhex()))
        val shareKey = shared.hex().padStart(64, '0').substring(0, 32)
        return KeyEntry(keyIdent, shareKey)
    }

    private fun keyFor(host: String): KeyEntry = synchronized(lock) {
        val eufylife = host.endsWith(".eufylife.com")
        if (!eufylife) {
            megaKey?.let { if (System.currentTimeMillis() - it.createdAt < 12 * 3600_000L) return it }
            val k = exchangeKey("app-openapi-${region()}.eufy.com", false)
            megaKey = k
            session?.let { s -> session = s.copy(shareKey = k.shareKey, keyIdent = k.keyIdent, savedAt = System.currentTimeMillis()).also(store::saveSession) }
            k
        } else {
            hostKeys[host]?.let { if (System.currentTimeMillis() - it.createdAt < 12 * 3600_000L) return it }
            exchangeKey(host, true).also { hostKeys[host] = it }
        }
    }

    private fun dropKey(host: String, entry: KeyEntry) = synchronized(lock) {
        if (host.endsWith(".eufylife.com")) {
            if (hostKeys[host] === entry) hostKeys.remove(host)
        } else if (megaKey === entry) megaKey = null
    }

    // ---------------------------------------------------------------------------------------------
    // Signed, encrypted POST (SDK `postSigned`)

    private fun encryptBody(plain: String, shareKey: String): String {
        val iv = Crypto.randomBytes(16)
        return Base64.getEncoder().encodeToString(iv + Crypto.aesCbcEncrypt(shareKey.unhex().copyOf(16), iv, plain.toByteArray()))
    }

    private fun decryptBody(b64: String, shareKey: String): String {
        val raw = Base64.getDecoder().decode(b64)
        return String(Crypto.aesCbcDecrypt(shareKey.unhex().copyOf(16), raw.copyOfRange(0, 16), raw, 16, raw.size - 16))
    }

    private fun postSignedBlocking(host: String, path: String, body: Any?, authed: Boolean, retried: Boolean = false, extraHeaders: Map<String, String> = emptyMap()): JsonElement? {
        val entry = keyFor(host)
        val s = session
        if (authed && s == null) throw SessionExpiredException("not logged in")
        val encBody = encryptBody(jsonString(body ?: emptyMap<String, Any>()), entry.shareKey)
        val wantsText = path.contains("/passport/") || host.endsWith(".eufylife.com")
        val preferred = synchronized(lock) { contentTypeByHost[host] } ?: if (wantsText) "text/plain" else "application/json"
        val order = if (preferred == "text/plain") listOf("text/plain", "application/json") else listOf("application/json", "text/plain")
        var lastCode: Int? = null
        var lastStatus = 0
        var lastMsg: String? = null
        for (ct in order) {
            val ts = (System.currentTimeMillis() / 1000).toString()
            val once = Crypto.randomBytes(16).hex()
            val sig = Crypto.hmacSha256(entry.shareKey.substring(0, 32).toByteArray(), "$ts+$once+$encBody".toByteArray()).hex()
            val headers = LinkedHashMap(baseHeaders(s))
            headers["content-type"] = ct
            headers += mapOf(
                "x-encryption-info" to "algo_ecdh", "x-key-ident" to entry.keyIdent, "x-request-ts" to ts,
                "x-request-once" to once, "x-signature" to sig, "x-replay-info" to "replay",
            )
            headers += extraHeaders
            if (authed && s != null) headers += authHeaders(s)
            val res = httpPost("https://$host$path", encBody, headers, ct)
            val code = res.json["code"].int
            if (res.status == 200 && code == 0) {
                synchronized(lock) { contentTypeByHost[host] = ct }
                val data = res.json["data"]
                val enc = data.str
                if (enc != null && enc.isNotEmpty() && data is kotlinx.serialization.json.JsonPrimitive && data.isString) {
                    val pt = decryptBody(enc, entry.shareKey)
                    return parseJsonOrNull(pt) ?: kotlinx.serialization.json.JsonPrimitive(pt)
                }
                return data
            }
            lastCode = code; lastStatus = res.status
            lastMsg = res.json["msg"].str ?: res.text.take(200)
            val retryable = (res.status == 403 && code == 4416) || code == 10000 || res.status == 400
            if (!retryable) break
        }
        val identityError = authed && (lastCode == 4404 || (lastMsg ?: "").contains("identity error", true))
        if (identityError && !retried) {
            log("[cloud] identity error: re-exchanging the session key")
            dropKey(host, entry)
            return postSignedBlocking(host, path, body, authed, true, extraHeaders)
        }
        val tokenRejected = authed && ((identityError && retried) || (lastStatus == 401 && isTokenRejection(lastCode, lastMsg)))
        if (tokenRejected) throw SessionExpiredException("$path failed ($lastStatus/$lastCode): ${scrub(lastMsg)}")
        throw EufyCloudException("$path failed ($lastStatus/$lastCode): ${scrub(lastMsg)}", lastCode, lastStatus)
    }

    private fun isTokenRejection(code: Int?, msg: String?): Boolean =
        code == 26084 || Regex("user_id is empty|invalid[^,]*\\btoken\\b|\\btoken\\b[^,]*(expired|error|not exist)|kicked|(?:\\btoken\\b|\\bsession\\b)[^,]*does not exist|unauthor", RegexOption.IGNORE_CASE).containsMatchIn(msg ?: "")

    private fun scrub(msg: String?): String = (msg ?: "").replace(Regex("[A-Fa-f0-9]{24,}"), "***")

    suspend fun post(service: String, path: String, body: Any? = emptyMap<String, Any>(), extraHeaders: Map<String, String> = emptyMap()): JsonElement? =
        withContext(Dispatchers.IO) { postSignedBlocking("app-$service-${region()}.eufy.com", path, body, true, extraHeaders = extraHeaders) }

    // ---------------------------------------------------------------------------------------------
    // Data

    /** Raw device records across all houses (`get_devs_list` entries), as the SDK's `DeviceRegistry.getDevices` reads them. */
    suspend fun deviceRecords(): List<JsonObject> {
        requireSession()
        val bodies = mutableListOf<Map<String, Any>>(emptyMap())
        try {
            val houses = post("house", "/app/house/get_house_list")
            for (h in houses["house_infos"].arr ?: emptyList()) h["house_id"]?.let { bodies += mapOf("house_id" to (it.toPlain() ?: "")) }
        } catch (e: SessionExpiredException) {
            throw e
        } catch (e: Exception) {
            log("[cloud] house list: ${e.message}")
        }
        val seen = LinkedHashMap<String, JsonObject>()
        var lastError: Exception? = null
        for (b in bodies) {
            try {
                val res = post("house", "/app/house/get_devs_list", b)
                for (d in res["devices"].arr ?: emptyList()) {
                    val o = d.obj ?: continue
                    val sn = o["device_sn"].str ?: continue
                    seen[sn] = o
                }
            } catch (e: SessionExpiredException) {
                throw e
            } catch (e: Exception) {
                lastError = e
                log("[cloud] devs list: ${e.message}")
            }
        }
        if (seen.isEmpty() && lastError != null) throw lastError
        return seen.values.toList()
    }

    /** Tell eufy where to send this phone's pushes (the SDK's `registerPushToken`: three calls, the first two count). */
    suspend fun registerPushToken(token: String) = withContext(Dispatchers.IO) {
        postSignedBlocking("app-push-${region()}.eufy.com", "/app/push/register_push_token",
            mapOf("is_notification_enable" to true, "token" to token, "voip_token" to ""), true)
        postSignedBlocking(securityAppHost(), "/v1/apppush/register_push_token",
            mapOf("is_notification_enable" to true, "token" to token, "transaction" to System.currentTimeMillis().toString()), true)
        runCatching {
            postSignedBlocking(securityAppHost(), "/v1/app/review/app_push_check",
                mapOf("app_type" to "eufySecurity", "transaction" to System.currentTimeMillis().toString()), true)
        }
        Unit
    }

    /** Download a push picture (only from eufy's media hosts), with the session's headers. Null when refused. */
    suspend fun downloadMedia(url: String): ByteArray? = withContext(Dispatchers.IO) {
        val s = requireSession()
        val u = url.toHttpUrlOrNull() ?: return@withContext null
        val okHost = Regex("^security-app(-(eu|ie))?\\.eufylife\\.com$").matches(u.host) ||
            Regex("^zhixin-security-[a-z0-9-]+\\.s3(\\.[a-z0-9-]+)?\\.amazonaws\\.com$").matches(u.host)
        if (u.scheme != "https" || !okHost) return@withContext null
        // The session's token goes only to eufy's own hosts; the S3 links are presigned and need none.
        val req = Request.Builder().url(u).apply {
            if (u.host.endsWith(".eufylife.com")) {
                header("x-auth-token", s.authToken)
                header("gtoken", Crypto.md5Hex(s.accountUserId.ifEmpty { s.userId }))
                header("app-name", "eufy_mega")
                header("model-type", "PHONE")
            }
        }.get().build()
        http.newCall(req).execute().use { res ->
            if (!res.isSuccessful) return@withContext null
            val b = res.body.bytes()
            if (b.size > 10 * 1024 * 1024) null else b
        }
    }

    private fun securityAppHost(): String {
        val shard = region().substringBefore('-')
        return if (shard == "us") "security-app.eufylife.com" else "security-app-$shard.eufylife.com"
    }

    /**
     * The station's DSK key (SDK `getDskKeys`): what eufy's P2P lookup servers want before they'll tell us where the
     * station is, for connecting from outside the LAN. Null when the cloud has none.
     */
    suspend fun dskKey(stationSn: String, category: String?): Pair<String, Long?>? {
        val out = post(
            "devicerelation", "/app/devicerelation/get_dsk_keys",
            mapOf(
                "device_dsks" to listOf(mapOf("invalid_dsk" to "", "device_sn" to stationSn, "category" to (category ?: "eufy_security"))),
                "invalid_dsks" to mapOf(stationSn to ""),
                "station_sns" to listOf(stationSn),
            ),
        )
        val list = out["device_dsks"].arr ?: out.arr
        val row = list?.firstOrNull { it["device_sn"].str == stationSn } ?: return null
        val key = row["dsk_key"].str?.takeIf { it.isNotEmpty() } ?: return null
        // `expiration`: unix time (seconds, or ms); null when absent.
        val exp = row["expiration"]?.toPlain()?.toString()?.toDoubleOrNull()?.toLong()?.let { if (it < 100_000_000_000L) it * 1000 else it }
        return key to exp
    }

    /** `[{cipher_id, ecc_private_key, private_key}]` for a station's cipher ids. `userId` = the station's admin user id. */
    suspend fun ciphers(cipherIds: List<Int>, userId: String, stationSn: String): List<JsonObject> = withContext(Dispatchers.IO) {
        val out = postSignedBlocking(securityAppHost(), "/v3/app/cipher/get_ciphers", mapOf("cipher_ids" to cipherIds, "user_id" to userId, "station_sn" to stationSn), true)
        val list = out.arr ?: out["ciphers"].arr ?: out["data"].arr
        list?.mapNotNull { it.obj } ?: emptyList()
    }

    /** One setting as eufy's cloud keeps it: the param type and its value as text. */
    data class CloudParam(val type: Int, val value: String)

    /** What [uploadDevsParams] sends (for showing it without sending it). */
    class ParamUpload(val host: String, val path: String, val body: Map<String, Any?>)

    fun paramUpload(deviceSn: String, stationSn: String, params: List<CloudParam>) =
        ParamUpload(securityAppHost(), PARAM_UPLOAD_PATH, paramUploadBody(deviceSn, stationSn, params))

    /**
     * Store device params in eufy's cloud copy, as the eufy app does after a setting write the device accepted (the
     * plugins' `update: {needUpdate, cmd, paramValue}`). Without it the cloud keeps the old value and hands it back
     * to the camera when it next restarts. Endpoint and body are the ones eufy's plugin scripts spell out for their
     * own cloud-only settings: `{http: {path: "v3/app/upload_devs_params", method: "post", domain: "eufy_security",
     * body: {device_sn, station_sn, params: [{param_type, param_value}]}}}`, sent like the other security-app calls.
     *
     * THIS WRITES TO THE ACCOUNT. Only ever called after a setting change the user made; never from a probe or test.
     */
    suspend fun uploadDevsParams(deviceSn: String, stationSn: String, params: List<CloudParam>): Unit = withContext(Dispatchers.IO) {
        val r = paramUpload(deviceSn, stationSn, params)
        postSignedBlocking(r.host, r.path, r.body, true)
        Unit
    }

    // ---------------------------------------------------------------------------------------------
    // Password login (ported for completeness; the backend never runs it by itself)

    private var pendingCaptchaId: String? = null
    private var loginRegion: String? = null

    /** Step 1 of a fresh login. Never called implicitly: resuming a stored session is the normal path. */
    suspend fun login(email: String, password: String, country: String, captchaId: String? = null, answer: String? = null, verifyCode: String? = null): LoginResult = withContext(Dispatchers.IO) {
        val cc = country.uppercase()
        var region = loginRegion ?: run {
            val res = httpPost("https://mega-us-pr.eufy.com/passport/estimate_domain", jsonString(mapOf("ab" to cc.lowercase(), "mode" to 1)), baseHeaders(null, cc), "application/json")
            val domain = res.json["data"]["domain"].str ?: ""
            when {
                domain.contains("-eu-") -> "eu-pr"
                else -> "us-pr"
            }.also { loginRegion = it }
        }
        // A provisional identity so the key exchange + signed call carry consistent headers. A first step (email +
        // password) always starts a fresh one; the captcha and code steps continue with it. The device id is random
        // per sign-in, NOT the SDK's md5(email), which other SDK clients (the eufy-fix server) share.
        val firstStep = captchaId == null && answer == null && verifyCode == null
        val identity = session?.takeIf { !firstStep } ?: EufySession(
            userId = "", accountUserId = "", authToken = "", geoKey = null, region = region, countryCode = cc,
            estimatedDomain = "mega-$region.eufy.com",
            openudid = java.util.UUID.randomUUID().toString().replace("-", "").substring(0, 16),
            // The tablet slot (eufy: two phones + one tablet + one web portal per account), so this app doesn't
            // sign the eufy app (a phone) or the eufy-fix server (a phone) out.
            phoneModel = "SM-X910", mediaUserAgent = null, shareKey = "", keyIdent = "", tokenExpiresAt = 0,
            modelType = "PAD",
        )
        session = identity.copy(region = region)
        val ec = Crypto.generateEc()
        val shared = Crypto.ecdh(ec.privateKey, Crypto.ecPublic(SERVER_STATIC_PUBLIC_KEY_HEX.unhex()))
        val encPw = Base64.getEncoder().encodeToString(Crypto.aesCbcEncrypt(shared, shared.copyOf(16), password.toByteArray()))
        val body = linkedMapOf<String, Any?>(
            "email" to email, "password" to encPw, "ab" to cc,
            "client_secret_info" to mapOf("public_key" to ec.publicUncompressed.hex()),
            "answer" to (answer ?: ""), "captcha_id" to (captchaId ?: pendingCaptchaId.takeIf { answer != null } ?: ""),
            "verify_code" to (verifyCode ?: ""), "login_id" to "",
        )
        val res = try {
            postSignedBlocking("app-passport-$region.eufy.com", "/passport/login", body, authed = verifyCode != null)
        } catch (e: EufyCloudException) {
            if (e.code == 100032 || e.code == 100033) {
                val cap = postSignedBlocking("app-passport-$region.eufy.com", "/passport/generate/captcha", emptyMap<String, Any>(), false)
                pendingCaptchaId = cap["captcha_id"].str
                return@withContext LoginResult.Captcha(pendingCaptchaId ?: "", cap["item"].str, e.code == 100033)
            }
            throw e
        }
        val userId = res["ap_cloud_user_id"].str ?: res["user_id"].str ?: throw EufyCloudException("login returned no session")
        val token = res["auth_token"].str ?: res["token"].str ?: throw EufyCloudException("login returned no token")
        var s = session!!.copy(
            userId = userId, accountUserId = res["user_id"].str ?: userId, authToken = token, geoKey = res["geo_key"].str,
            tokenExpiresAt = res["token_expires_at"].long ?: 0, savedAt = System.currentTimeMillis(),
        )
        session = s
        val twoFactor = (res["fa_info"]["info"].let { it != null && it !is kotlinx.serialization.json.JsonNull && it.str != "" }) && verifyCode == null
        if (!twoFactor) {
            // SDK: a fresh (authed) key exchange once the token is issued, then persist.
            synchronized(lock) { megaKey = null }
            val k = keyFor("app-openapi-$region.eufy.com")
            s = s.copy(shareKey = k.shareKey, keyIdent = k.keyIdent)
            session = s
        }
        if (twoFactor) {
            postSignedBlocking("app-push-$region.eufy.com", "/app/sendmsg/verify_code", mapOf("biz_type" to 1004, "message_type" to 2, "transaction" to System.currentTimeMillis().toString()), true)
            return@withContext LoginResult.TwoFactor
        }
        store.saveSession(s)
        LoginResult.Ok(s)
    }

    companion object {
        const val PARAM_UPLOAD_PATH = "/v3/app/upload_devs_params"

        /** `{device_sn, station_sn, params: [{param_type, param_value}]}`; values are text, as the cloud stores them. */
        fun paramUploadBody(deviceSn: String, stationSn: String, params: List<CloudParam>): Map<String, Any?> = linkedMapOf(
            "device_sn" to deviceSn,
            "station_sn" to stationSn,
            "params" to params.map { linkedMapOf("param_type" to it.type, "param_value" to it.value) },
        )

        const val APP_VERSION = "6.0.41_26142"
        const val EUFY_MEGA_LOCAL_KEY_HEX = "2500a7d5617812f9d52515b2c8f20a3d"
        const val EUFYLIFE_LOCAL_KEY_HEX = "118c12c81e211149304bd70a0c071d01"
        const val SERVER_STATIC_PUBLIC_KEY_HEX =
            "04c5c00c4f8d1197cc7c3167c52bf7acb054d722f0ef08dcd7e0883236e0d72a3868d9750cb47fa4619248f3d83f0f662671dadc6e2d31c2f41db0161651c7c076"
    }
}
