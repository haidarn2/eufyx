package dev.eufyfix.core.direct.push

import dev.eufyfix.core.direct.parseJsonOrNull
import dev.eufyfix.core.direct.jsonString
import dev.eufyfix.core.direct.str
import dev.eufyfix.core.direct.get
import okhttp3.FormBody
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.security.SecureRandom
import java.util.Base64

/** What a push registration leaves behind (kept between runs; the token is what eufy sends to). */
data class PushCreds(
    val fid: String,
    /** Google's check-in ids, as unsigned decimals. */
    val androidId: String,
    val securityToken: String,
    val fcmToken: String,
    val createdAt: Long,
)

/**
 * Registers for eufy's pushes the way the eufy Android app does (a port of the SDK's `FcmRegistrar`): a Firebase
 * installation in eufy's project, a Google check-in (a device id + secret for the MCS connection), then a GCM
 * `register3` for eufy's sender id. Messages then arrive as plain `app_data` over MCS ([McsClient]); no web-push
 * encryption is involved.
 */
internal class FcmRegistrar(private val http: OkHttpClient, private val log: (String) -> Unit) {
    fun register(): PushCreds {
        val fid = newFid()
        val authToken = install(fid)
        val (androidId, securityToken) = checkin()
        val token = register3(fid, authToken, androidId, securityToken)
        log("[push] registered with Google (device ${androidId.takeLast(4)})")
        return PushCreds(fid, androidId, securityToken, token, System.currentTimeMillis())
    }

    private fun newFid(): String {
        val b = ByteArray(17).also { SecureRandom().nextBytes(it) }
        b[0] = (0x70 + ((b[0].toInt() and 0xFF) % 16)).toByte()
        return Base64.getUrlEncoder().withoutPadding().encodeToString(b).take(22)
    }

    /** Firebase installation: returns the FIS auth token register3 wants. */
    private fun install(fid: String): String {
        val body = jsonString(mapOf("fid" to fid, "appId" to APP_ID, "authVersion" to "FIS_v2", "sdkVersion" to "a:16.3.1"))
        val req = Request.Builder()
            .url("https://firebaseinstallations.googleapis.com/v1/projects/$PROJECT_ID/installations")
            .header("X-Android-Package", PACKAGE)
            .header("X-Android-Cert", CERT_SHA1)
            .header("x-goog-api-key", API_KEY)
            .post(body.toRequestBody("application/json".toMediaType()))
            .build()
        http.newCall(req).execute().use { res ->
            val text = res.body.string()
            if (res.code != 200) throw PushException("Firebase installation failed (HTTP ${res.code})")
            return parseJsonOrNull(text)?.get("authToken")?.get("token")?.str ?: throw PushException("Firebase installation: no auth token")
        }
    }

    /** Google check-in: a device id and its secret (both fixed64, kept as unsigned decimals). */
    private fun checkin(): Pair<String, String> {
        val msg = ProtoWriter().apply {
            int(2, 0) // androidId
            message(4) {
                message(1) {
                    string(1, "google/razor/flo:5.0.1/LRX22C/1602158:user/release-keys")
                    string(2, "flo"); string(3, "google"); string(4, "FLO-04.04"); string(6, "android-google")
                }
                int(2, 0) // lastCheckinMs
            }
            string(6, "en")
            int(7, 1234567890)
            string(12, "GMT")
            int(14, 3)
            int(20, 0)
            int(22, 0)
        }.toByteArray()
        val req = Request.Builder().url("https://android.clients.google.com/checkin")
            .post(msg.toRequestBody("application/x-protobuf".toMediaType())).build()
        http.newCall(req).execute().use { res ->
            val bytes = res.body.bytes()
            if (res.code != 200) throw PushException("Google check-in failed (HTTP ${res.code})")
            val m = ProtoMessage.parse(bytes)
            val id = m.long(7) ?: throw PushException("check-in: no device id")
            val secret = m.long(8) ?: throw PushException("check-in: no secret")
            return id.toULong().toString() to secret.toULong().toString()
        }
    }

    private fun register3(fid: String, fisToken: String, androidId: String, securityToken: String): String {
        var last = "no answer"
        for (attempt in 1..5) {
            val form = FormBody.Builder()
                .add("X-subtype", SENDER_ID).add("sender", SENDER_ID).add("X-app_ver", "741").add("X-osv", "25")
                .add("X-cliv", "fiid-20.2.0").add("X-gmsv", "201216023").add("X-appid", fid).add("X-scope", "*")
                .add("X-Goog-Firebase-Installations-Auth", fisToken).add("X-gmp_app_id", APP_ID)
                .add("X-firebase-app-name-hash", "R1dAH9Ui7M-ynoznwBdw01tLxhI").add("X-Firebase-Client-Log-Type", "1")
                .add("app", PACKAGE).add("device", androidId).add("app_ver", "741").add("gcm_ver", "201216023")
                .add("plat", "0").add("cert", CERT_SHA1).add("target_ver", "28")
                .build()
            val req = Request.Builder().url("https://android.clients.google.com/c2dm/register3")
                .header("Authorization", "AidLogin $androidId:$securityToken")
                .header("app", PACKAGE).header("gcm_ver", "201216023").header("User-Agent", "Android-GCM/1.5")
                .post(form).build()
            val text = http.newCall(req).execute().use { it.body.string() }
            Regex("token=(.+)").find(text)?.let { return it.groupValues[1].trim() }
            last = text.take(80)
            Thread.sleep(1000L * attempt)
        }
        throw PushException("GCM registration failed: $last")
    }

    companion object {
        // eufy's Firebase project, as its Android app identifies itself (public values from the SDK).
        const val PROJECT_ID = "batterycam-3250a"
        const val API_KEY = "AIzaSyCSz1uxGrHXsEktm7O3_wv-uLGpC9BvXR8"
        const val APP_ID = "1:348804314802:android:440a6773b3620da7"
        const val SENDER_ID = "348804314802"
        const val PACKAGE = "com.oceanwing.battery.cam"
        const val CERT_SHA1 = "F051262F9F99B638F3C76DE349830638555B4A0A"
    }
}

class PushException(msg: String) : Exception(msg)
