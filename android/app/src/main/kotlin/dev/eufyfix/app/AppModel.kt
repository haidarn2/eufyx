package dev.eufyfix.app

import android.app.Application
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapRegionDecoder
import android.graphics.Rect
import android.os.Build
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.eufyfix.app.backend.Backends
import dev.eufyfix.core.api.AuthState
import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.EufyAuth
import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.EufyBackend
import dev.eufyfix.core.api.RecordedEvent
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.time.LocalDate

data class CardPicture(val image: ImageBitmap, val takenAt: String?, val live: Boolean = false)

data class HomeState(
    val loading: Boolean = true,
    val error: String? = null,
    val cameras: List<Device> = emptyList(),
    val others: List<Device> = emptyList(),
    val pictures: Map<String, CardPicture> = emptyMap(),
    val noPicture: Set<String> = emptySet(),
    val activity: List<RecordedEvent>? = null,
    val activityError: String? = null,
)

/** Everything the screens share: the backend, the device list, card pictures and today's activity. */
class AppModel(app: Application) : AndroidViewModel(app) {
    val settings = Settings(app)
    var backend: EufyBackend = Backends.create(app, settings)
        private set

    /** Native mode only: null while it doesn't apply (server mode), else the sign-in state. */
    private val _auth = MutableStateFlow<AuthState?>(null)
    val auth: StateFlow<AuthState?> = _auth.asStateFlow()
    private var authApi: EufyAuth? = null

    private val _home = MutableStateFlow(HomeState())
    val home: StateFlow<HomeState> = _home.asStateFlow()
    private var refreshJob: Job? = null
    @Volatile private var foreground = true
    private var activityAt = 0L
    /** Cameras whose picture failed to load (network), retried when the app comes back. */
    private val pictureFailed = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()

    private val cache = HomeCache(app)

    init {
        showCached()
        startBackend()
        viewModelScope.launch {
            while (isActive) {
                delay(120_000)
                if (foreground) loadActivity()
            }
        }
    }

    /** Draw the home screen as last seen (devices + pictures from disk) while the live data loads. */
    private fun showCached() {
        val devices = cache.devices() ?: return
        val sorted = devices.sortedBy { it.name.lowercase() }
        _home.update { it.copy(cameras = sorted.filter { d -> d.kind == DeviceKind.CAMERA }, others = sorted.filter { d -> d.kind != DeviceKind.CAMERA }) }
        viewModelScope.launch {
            for (d in sorted.filter { it.kind == DeviceKind.CAMERA }) launch(Dispatchers.Default) {
                val (jpeg, at) = cache.picture(d.sn) ?: return@launch
                val bmp = decodeCard(jpeg) ?: return@launch
                _home.update { if (it.pictures.containsKey(d.sn)) it else it.copy(pictures = it.pictures + (d.sn to CardPicture(bmp.asImageBitmap(), at))) }
            }
        }
    }

    /** The app came to the front: reconnect early, retry pictures that failed, freshen a stale activity list. */
    fun onForeground() {
        android.util.Log.d("eufy-app", "foreground (was ${if (foreground) "foreground" else "background"})")
        if (foreground) return
        foreground = true
        (backend as? dev.eufyfix.core.direct.DirectBackend)?.resume()
        if (_auth.value?.let { it is AuthState.SignedIn } != false) {
            viewModelScope.launch {
                for (sn in pictureFailed.toList()) launch { loadPicture(sn) }
                if (System.currentTimeMillis() - activityAt > 60_000) loadActivity()
            }
        }
    }

    /** The app went to the background: let go of the HomeBase connections. */
    fun onBackground() {
        android.util.Log.d("eufy-app", "background (backend ${backend.javaClass.simpleName})")
        if (!foreground) return
        foreground = false
        (backend as? dev.eufyfix.core.direct.DirectBackend)?.pause()
    }

    fun reconnect() {
        runCatching { backend.close() }
        backend = Backends.create(getApplication(), settings)
        _home.value = HomeState()
        startBackend()
    }

    /** Server mode: load straight away. Native mode: resume the saved session first, or ask to sign in. */
    private fun startBackend() {
        if (settings.mode != "direct" || !Backends.directAvailable) {
            _auth.value = null
            refresh()
            return
        }
        val a = Backends.auth(getApplication()) ?: return
        authApi = a
        _auth.value = AuthState.Working
        viewModelScope.launch {
            val st = runCatching { a.resume() }.getOrElse { AuthState.Failed(it.message ?: it.toString()) }
            onAuth(st)
        }
    }

    private fun onAuth(st: AuthState) {
        _auth.value = st
        if (st is AuthState.SignedIn) {
            // A resumed session is already in the backend made at start; only a fresh sign-in needs a new one
            // (two backends would mean two HomeBase connections).
            if ((backend as? dev.eufyfix.core.direct.DirectBackend)?.loggedIn != true) {
                runCatching { backend.close() }
                backend = Backends.create(getApplication(), settings)
            }
            refresh()
        }
    }

    fun signIn(email: String, password: String, country: String) = authStep { it.signIn(email, password, country) }
    fun captcha(answer: String) = authStep { it.captcha(answer) }
    fun verify(code: String) = authStep { it.verify(code) }

    fun signOut() = viewModelScope.launch {
        runCatching { authApi?.signOut() }
        // Drop the backend holding the old session, so the next sign-in starts clean.
        runCatching { backend.close() }
        backend = Backends.create(getApplication(), settings)
        pictureFailed.clear()
        cache.clear()
        _auth.value = AuthState.SignedOut
        _home.value = HomeState()
    }

    private fun authStep(step: suspend (EufyAuth) -> AuthState) {
        val a = authApi ?: return
        _auth.value = AuthState.Working
        viewModelScope.launch { onAuth(runCatching { step(a) }.getOrElse { AuthState.Failed(it.message ?: it.toString()) }) }
    }

    fun refresh() {
        refreshJob?.cancel()
        refreshJob = viewModelScope.launch {
            _home.update { it.copy(loading = true, error = null) }
            val devices = try {
                backend.devices(refresh = true)
            } catch (e: Exception) {
                _home.update { it.copy(loading = false, error = e.message ?: e.toString(), activity = it.activity ?: emptyList()) }
                return@launch
            }
            val sorted = devices.sortedBy { it.name.lowercase() }
            withContext(Dispatchers.IO) { cache.saveDevices(sorted) }
            _home.update {
                it.copy(
                    loading = false,
                    cameras = sorted.filter { d -> d.kind == DeviceKind.CAMERA },
                    others = sorted.filter { d -> d.kind != DeviceKind.CAMERA },
                )
            }
            // Pictures in parallel (the HomeBase serialises them anyway; the first ones show quickly).
            for (d in sorted.filter { it.kind == DeviceKind.CAMERA }) launch { loadPicture(d.sn) }
            loadActivity()
        }
    }

    fun device(sn: String): Device? = _home.value.cameras.firstOrNull { it.sn == sn } ?: _home.value.others.firstOrNull { it.sn == sn }

    suspend fun loadPicture(sn: String, live: Boolean = false, retry: Boolean = true) {
        val pic = try {
            if (live) backend.snapshot(sn) else backend.latestPicture(sn)
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            android.util.Log.w("eufy-app", "picture for ${sn.takeLast(4)} failed: ${e.message ?: e}")
            if (!live) {
                pictureFailed += sn
                // One quick retry (a connection still coming up); after that, when the app comes back.
                if (retry) { delay(4_000); if (foreground) return loadPicture(sn, retry = false) }
            }
            return
        }
        if (!live) pictureFailed -= sn
        if (pic == null) {
            if (!live) _home.update { it.copy(noPicture = it.noPicture + sn) }
            return
        }
        // Same picture as the one on the card (from the disk cache or a previous load): nothing to do.
        val shown = _home.value.pictures[sn]
        if (!live && shown != null && !shown.live && pic.takenAt != null && shown.takenAt == pic.takenAt) return
        if (!live) withContext(Dispatchers.IO) { cache.savePicture(sn, pic.jpeg, pic.takenAt) }
        val bmp = withContext(Dispatchers.Default) { decodeCard(pic.jpeg) } ?: return
        _home.update { it.copy(pictures = it.pictures + (sn to CardPicture(bmp.asImageBitmap(), pic.takenAt, live)), noPicture = it.noPicture - sn) }
    }

    fun snapshot(sn: String) = viewModelScope.launch { loadPicture(sn, live = true) }

    suspend fun loadActivity() {
        val cams = _home.value.cameras
        if (cams.isEmpty()) return
        val day = LocalDate.now().toString()
        try {
            val all = coroutineScopeEvents(cams.map { it.sn }, day)
            activityAt = System.currentTimeMillis()
            _home.update { it.copy(activity = all.sortedByDescending { e -> e.start }, activityError = null) }
        } catch (e: Exception) {
            _home.update { it.copy(activityError = e.message ?: e.toString()) }
        }
    }

    private suspend fun coroutineScopeEvents(sns: List<String>, day: String): List<RecordedEvent> = kotlinx.coroutines.coroutineScope {
        sns.map { sn -> async { runCatching { backend.events(sn, day) }.getOrDefault(emptyList()) } }.awaitAll().flatten()
    }

    override fun onCleared() {
        runCatching { backend.close() }
    }

    companion object {
        /**
         * Decode a card picture at about card size. A stacked dual-lens picture (taller than wide) is cropped to
         * its top half, the wide lens, without decoding the rest.
         */
        fun decodeCard(jpeg: ByteArray, targetWidth: Int = 1080): Bitmap? {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size, bounds)
            val w = bounds.outWidth
            val h = bounds.outHeight
            if (w <= 0 || h <= 0) return null
            var sample = 1
            while (w / (sample * 2) >= targetWidth) sample *= 2
            val opts = BitmapFactory.Options().apply {
                inSampleSize = sample
                inPreferredConfig = Bitmap.Config.ARGB_8888 // RGB_565 banded visibly on night pictures
            }
            return if (h > w * 0.9) {
                val dec = if (Build.VERSION.SDK_INT >= 31) BitmapRegionDecoder.newInstance(jpeg, 0, jpeg.size) else @Suppress("DEPRECATION") BitmapRegionDecoder.newInstance(jpeg, 0, jpeg.size, false)
                dec?.decodeRegion(Rect(0, 0, w, h / 2), opts).also { dec?.recycle() }
            } else BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size, opts)
        }
    }
}

/** Persistent app settings. */
class Settings(context: Context) {
    private val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    /** "direct" (this phone talks to eufy and the HomeBase) or "server" (an eufy-fix server). */
    var mode: String
        get() = prefs.getString("mode", "direct") ?: "direct"
        set(v) = prefs.edit().putString("mode", v).apply()

    var serverUrl: String
        get() = prefs.getString("serverUrl", "http://10.0.2.2:8080") ?: "http://10.0.2.2:8080"
        set(v) = prefs.edit().putString("serverUrl", v).apply()

    var muted: Boolean
        get() = prefs.getBoolean("muted", false)
        set(v) = prefs.edit().putBoolean("muted", v).apply()

    fun lensView(sn: String): String = prefs.getString("lens.$sn", "both") ?: "both"
    fun setLensView(sn: String, v: String) = prefs.edit().putString("lens.$sn", v).apply()

    var playbackSpeed: Int
        get() = prefs.getInt("pbSpeed", 1)
        set(v) = prefs.edit().putInt("pbSpeed", v).apply()

    /** The home screen's camera order (serial numbers), as arranged by dragging; empty = by name. */
    var cameraOrder: List<String>
        get() = prefs.getString("cameraOrder", "")?.split(',')?.filter { it.isNotBlank() } ?: emptyList()
        set(v) = prefs.edit().putString("cameraOrder", v.joinToString(",")).apply()
}
