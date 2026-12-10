package dev.eufyfix.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInstaller
import android.os.Build
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.File
import java.security.MessageDigest
import java.util.concurrent.TimeUnit

/**
 * Updates from the public GitHub releases: a check when the app starts (at most twice a day; Settings can turn it
 * off), then the release's `eufyx-<ver>-android.apk` is downloaded, checked against the release's `SHA256SUMS.txt`
 * and handed to Android's installer, which asks before installing. Only a release build can take a release APK
 * (the debug build is signed with another key): there the update opens the releases page instead.
 *
 * A release counts as newer when its version is higher, or when it's the same version re-published: a different APK
 * uploaded after this one was installed.
 */
object Updates {
    const val RELEASES_PAGE = "https://github.com/haidarn2/eufyx/releases/latest"
    private const val LATEST = "https://api.github.com/repos/haidarn2/eufyx/releases/latest"
    private const val EVERY_MS = 12 * 3600_000L

    data class Release(val version: String, val url: String, val sha256: String)

    sealed interface State {
        data object Idle : State
        data object Checking : State
        data object UpToDate : State
        data class Available(val release: Release) : State
        data class Downloading(val release: Release, val progress: Float) : State
        /** Handed to Android's installer (it asks, then replaces the app). */
        data class Installing(val release: Release) : State
        data class Failed(val message: String) : State
    }

    private val _state = MutableStateFlow<State>(State.Idle)
    val state: StateFlow<State> = _state
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val http by lazy { OkHttpClient.Builder().callTimeout(120, TimeUnit.SECONDS).build() }
    private val json = Json { ignoreUnknownKeys = true }

    fun debuggable(context: Context) = context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0

    private fun prefs(context: Context) = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
    fun auto(context: Context) = prefs(context).getBoolean("autoUpdate", true)
    fun setAuto(context: Context, on: Boolean) = prefs(context).edit().putBoolean("autoUpdate", on).apply()

    /**
     * At start: check when it's on and the last check is old enough, or found a release (what was found isn't kept
     * when Android ends the app, and the header's Update button needs it).
     */
    fun maybeCheck(context: Context) {
        val p = prefs(context)
        if (!auto(context)) return
        if (!p.getBoolean("updateFound", false) && System.currentTimeMillis() - p.getLong("updateCheckedAt", 0) < EVERY_MS) return
        check(context, asked = false)
    }

    /**
     * The app is back in front: an install whose confirmation was left unanswered (no word from Android since) can
     * be started again. (Answered, Android's word comes within moments, or the app is replaced.)
     */
    fun resumed() {
        val s = _state.value as? State.Installing ?: return
        scope.launch {
            kotlinx.coroutines.delay(3_000)
            _state.compareAndSet(s, State.Available(s.release))
        }
    }

    fun check(context: Context, asked: Boolean) {
        val app = context.applicationContext
        if (_state.value is State.Checking || _state.value is State.Downloading || _state.value is State.Installing) return
        _state.value = State.Checking
        scope.launch {
            _state.value = runCatching { latest(app) }.fold(
                onSuccess = { rel ->
                    prefs(app).edit().putLong("updateCheckedAt", System.currentTimeMillis()).putBoolean("updateFound", rel != null).apply()
                    if (rel != null) State.Available(rel) else State.UpToDate
                },
                onFailure = { if (asked) State.Failed(it.message ?: "no answer") else State.Idle },
            )
        }
    }

    fun install(context: Context) {
        val rel = (_state.value as? State.Available)?.release ?: return
        val app = context.applicationContext
        _state.value = State.Downloading(rel, 0f)
        scope.launch {
            _state.value = runCatching { downloadAndInstall(app, rel); State.Installing(rel) }
                .getOrElse { State.Failed(it.message ?: "the download failed") }
        }
    }

    private fun latest(context: Context): Release? {
        val req = Request.Builder().url(LATEST).header("Accept", "application/vnd.github+json")
            .header("User-Agent", "eufyX (Android)").build()
        val j = http.newCall(req).execute().use { r ->
            if (!r.isSuccessful) error("GitHub answered ${r.code}")
            json.parseToJsonElement(r.body!!.string()).jsonObject
        }
        val version = j["tag_name"]?.jsonPrimitive?.content.orEmpty().removePrefix("v")
        val assets = j["assets"]?.jsonArray?.map { it.jsonObject }.orEmpty()
        fun name(a: JsonObject) = a["name"]?.jsonPrimitive?.content.orEmpty()
        val apk = assets.firstOrNull { name(it).endsWith("-android.apk") } ?: return null
        val sums = assets.firstOrNull { name(it) == "SHA256SUMS.txt" } ?: error("the release has no checksums")
        val sumsText = http.newCall(Request.Builder().url(sums["browser_download_url"]!!.jsonPrimitive.content).build()).execute().use { it.body!!.string() }
        val sha = checksumFor(sumsText, name(apk)) ?: error("the release's checksums don't list the APK")
        val uploaded = runCatching { java.time.Instant.parse(apk["updated_at"]!!.jsonPrimitive.content).toEpochMilli() }.getOrDefault(0L)
        val rel = Release(version, apk["browser_download_url"]!!.jsonPrimitive.content, sha)
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        val own = runCatching { sha256(File(context.applicationInfo.sourceDir).readBytes()) }.getOrNull()
        return rel.takeIf { isNewer(info.versionName ?: "0", version, own, info.lastUpdateTime, sha, uploaded) }
    }

    private fun downloadAndInstall(context: Context, rel: Release) {
        val bytes = http.newCall(Request.Builder().url(rel.url).build()).execute().use { r ->
            if (!r.isSuccessful) error("GitHub answered ${r.code}")
            val body = r.body!!
            val total = body.contentLength().toFloat()
            val out = java.io.ByteArrayOutputStream()
            val buf = ByteArray(64 * 1024)
            body.byteStream().use { input ->
                var last = 0L
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    if (total > 0 && System.currentTimeMillis() - last > 200) {
                        last = System.currentTimeMillis()
                        _state.value = State.Downloading(rel, out.size() / total)
                    }
                }
            }
            out.toByteArray()
        }
        if (sha256(bytes) != rel.sha256) error("the download doesn't match the release's checksum")
        val installer = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
            .apply { setAppPackageName(context.packageName) }
        val id = installer.createSession(params)
        installer.openSession(id).use { s ->
            s.openWrite("eufyx.apk", 0, bytes.size.toLong()).use { it.write(bytes); s.fsync(it) }
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
            val pi = PendingIntent.getBroadcast(context, id, Intent(context, InstallReceiver::class.java), flags)
            s.commit(pi.intentSender)
        }
    }

    /** Android's answer about the install: it needs the user's OK (shown here), or it failed. */
    class InstallReceiver : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
                PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                    @Suppress("DEPRECATION")
                    val confirm = (if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java) else intent.getParcelableExtra(Intent.EXTRA_INTENT)) ?: return
                    context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                }
                PackageInstaller.STATUS_SUCCESS -> _state.value = State.Idle
                // Turned down at Android's prompt: not a failure, the update is still there to take.
                PackageInstaller.STATUS_FAILURE_ABORTED -> (_state.value as? State.Installing)?.let { _state.value = State.Available(it.release) }
                else -> _state.value = State.Failed(intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "Android didn't install it")
            }
        }
    }

    fun sha256(b: ByteArray): String = MessageDigest.getInstance("SHA-256").digest(b).joinToString("") { "%02x".format(it) }

    /** `sha256 *name` (or `sha256  name`) lines: the hash for [name]. */
    fun checksumFor(sums: String, name: String): String? = sums.lineSequence().firstNotNullOfOrNull { l ->
        val parts = l.trim().split(Regex("\\s+"), limit = 2)
        if (parts.size == 2 && parts[1].trim().removePrefix("*") == name) parts[0].lowercase() else null
    }

    private fun parts(v: String) = v.split('.', '-').map { it.toLongOrNull() ?: 0 }

    private fun compare(a: List<Long>, b: List<Long>): Int {
        for (i in 0 until maxOf(a.size, b.size)) {
            val c = (a.getOrElse(i) { 0 }).compareTo(b.getOrElse(i) { 0 })
            if (c != 0) return c
        }
        return 0
    }

    /** Newer: a higher version; or the same version with a different APK uploaded after this one was installed. */
    fun isNewer(mine: String, theirs: String, ownSha: String?, installedAt: Long, theirSha: String, uploadedAt: Long): Boolean {
        val c = compare(parts(theirs), parts(mine))
        if (c != 0) return c > 0
        return ownSha != null && ownSha != theirSha && uploadedAt > installedAt + 60_000
    }
}
