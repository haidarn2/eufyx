package dev.eufyfix.core.direct.push

import dev.eufyfix.core.direct.get
import dev.eufyfix.core.direct.jsonString
import dev.eufyfix.core.direct.parseJsonOrNull
import dev.eufyfix.core.direct.str
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.security.SecureRandom
import java.util.Base64

/**
 * eufy's Firebase project, as its Android app identifies itself (public values from the SDK). The phone's own
 * Google service registers for eufy's sender id with an installation made here ([install]), and eufy then sends
 * its pushes to that token.
 */
object EufyFirebase {
    const val PROJECT_ID = "batterycam-3250a"
    const val API_KEY = "AIzaSyCSz1uxGrHXsEktm7O3_wv-uLGpC9BvXR8"
    const val APP_ID = "1:348804314802:android:440a6773b3620da7"
    const val SENDER_ID = "348804314802"
    private const val PACKAGE = "com.oceanwing.battery.cam"
    private const val CERT_SHA1 = "F051262F9F99B638F3C76DE349830638555B4A0A"

    /** A new Firebase installation in eufy's project: its id and auth token. Blocking. */
    fun install(http: OkHttpClient = OkHttpClient()): Pair<String, String> {
        val fid = newFid()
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
            val token = parseJsonOrNull(text)?.get("authToken")?.get("token")?.str ?: throw PushException("Firebase installation: no auth token")
            return fid to token
        }
    }

    private fun newFid(): String {
        val b = ByteArray(17).also { SecureRandom().nextBytes(it) }
        b[0] = (0x70 + ((b[0].toInt() and 0xFF) % 16)).toByte()
        return Base64.getUrlEncoder().withoutPadding().encodeToString(b).take(22)
    }
}

class PushException(msg: String) : Exception(msg)
