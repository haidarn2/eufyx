package dev.eufyfix.app

import android.app.Application
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapRegionDecoder
import android.graphics.Rect
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.eufyfix.app.backend.Backends
import dev.eufyfix.app.ui.LensView
import dev.eufyfix.core.api.AuthState
import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.EufyAuth
import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.EufyBackend
import dev.eufyfix.core.api.RecordedEvent
import dev.eufyfix.core.direct.scrubIds
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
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
)

/** One day of the events feed: every camera's events, newest first (`events` null until it has loaded once). */
data class EventsDay(
    val day: LocalDate,
    val events: List<RecordedEvent>? = null,
    val error: String? = null,
    val loading: Boolean = false,
)

/**
 * The events page: a feed of days, newest first, from [start] back. Older days are added one at a time as the list
 * is scrolled (at most [EVENTS_MAX_DAYS] per feed). [generation] changes whenever the feed starts over (another
 * start day), so the page knows to go back to the top.
 */
data class EventsState(
    val start: LocalDate = dev.eufyfix.core.api.HomeTime.today(),
    val days: List<EventsDay> = emptyList(),
    /** The feed holds [EVENTS_MAX_DAYS] days; no more are added (the page offers to continue from an older day). */
    val end: Boolean = false,
    val generation: Int = 0,
    /** Started on "today": moves on to the new day after midnight. */
    val followsToday: Boolean = true,
)

const val EVENTS_MAX_DAYS = 30

/** Everything the screens share: the backend, the device list, card pictures and the events page. */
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
    private var eventsAt = 0L
    /** Parent of the events feed's loads; replaced (and the loads cancelled) when the feed starts over. */
    private var eventsJob: Job = kotlinx.coroutines.SupervisorJob(viewModelScope.coroutineContext[Job])
    private var eventsGen = 0
    private val _events = MutableStateFlow(EventsState())
    val events: StateFlow<EventsState> = _events.asStateFlow()
    /** Event pictures: decoded in memory (by size), JPEGs on disk (they never change). */
    private val eventPics = object : android.util.LruCache<String, ImageBitmap>(24 * 1024 * 1024) {
        override fun sizeOf(key: String, value: ImageBitmap) = value.width * value.height * 4
    }
    private val eventDir = java.io.File(app.cacheDir, "events")
    /** Cameras whose picture failed to load (network), retried when the app comes back. */
    private val pictureFailed = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()

    private val cache = HomeCache(app)

    /** Bumped when the phone switches networks (players restart their stream over the new one). */
    private val _networkEpoch = MutableStateFlow(0)
    val networkEpoch: StateFlow<Int> = _networkEpoch.asStateFlow()
    private val connectivity = app.getSystemService(android.net.ConnectivityManager::class.java)
    /** The kind of network the phone is on: "wifi" | "cellular" | "ethernet" | "other". */
    @Volatile var networkKind: String = "other"
        private set
    private var networkJob: Job? = null
    private val networkCallback = object : android.net.ConnectivityManager.NetworkCallback() {
        private var current: android.net.Network? = null
        override fun onAvailable(network: android.net.Network) {
            val prev = current
            current = network
            val caps = runCatching { connectivity?.getNetworkCapabilities(network) }.getOrNull()
            networkKind = when {
                caps == null -> "other"
                caps.hasTransport(android.net.NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
                caps.hasTransport(android.net.NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
                caps.hasTransport(android.net.NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
                else -> "other"
            }
            if (prev != null && prev != network) viewModelScope.launch { onNetworkChanged() }
        }
    }

    /**
     * The default network changed (Wi-Fi <-> mobile data, another Wi-Fi): the HomeBase sessions' paths are gone.
     * Reconnect now rather than after the 15 s heartbeat timeout. Debounced: a switch often comes as a burst.
     */
    private fun onNetworkChanged() {
        networkJob?.cancel()
        networkJob = viewModelScope.launch {
            delay(400)
            if (!foreground) return@launch
            android.util.Log.d("eufy-app", "network switched: reconnecting")
            (backend as? dev.eufyfix.core.direct.DirectBackend)?.networkChanged()
            _networkEpoch.update { it + 1 }
        }
    }

    // (Declared before init: showCached() in init fills it.)
    private val continuous = androidx.compose.runtime.mutableStateMapOf<String, Boolean>()
    private var probeJob: Job? = null
    /** A player is open (the 24/7 probe waits: range answers aren't tagged by camera, so queries must not overlap). */
    @Volatile var playerOpen = false

    init {
        runCatching { connectivity?.registerDefaultNetworkCallback(networkCallback) }
        showCached()
        startBackend()
        viewModelScope.launch {
            while (isActive) {
                delay(120_000)
                val ev = _events.value
                if (foreground && eventsWatched && (ev.start == dev.eufyfix.core.api.HomeTime.today() || ev.followsToday)) loadEvents()
            }
        }
        viewModelScope.launch(Dispatchers.IO) { trimEventPictures() }
    }

    /**
     * Each HomeBase's face roster, saved for the notification service (it names recognised people). Read once a
     * session per station, after the device list loads.
     */
    private var peopleAt = 0L
    private fun refreshPeople(cams: List<Device>) {
        if (System.currentTimeMillis() - peopleAt < 30 * 60_000) return
        peopleAt = System.currentTimeMillis()
        viewModelScope.launch(Dispatchers.IO) {
            val all = HashMap<String, String>()
            for (cam in cams.distinctBy { it.stationSn }) {
                runCatching { backend.people(cam.sn) }.onSuccess { all.putAll(it) }
                    .onFailure { android.util.Log.d("eufy-app", "face roster from ${cam.stationSn?.takeLast(4)}: ${scrubIds(it.message)}") }
            }
            android.util.Log.d("eufy-app", "face roster: ${all.size} people (${all.values.count { dev.eufyfix.app.push.People.isStranger(it) }} unfamiliar)")
            if (all.isNotEmpty()) dev.eufyfix.app.push.People.save(getApplication(), all)
        }
    }

    /** The Events page's person filter, picked on the People page (null = everyone). */
    var eventsPerson by androidx.compose.runtime.mutableStateOf<dev.eufyfix.core.api.Person?>(null)

    /** Change or drop (null) loaded events in the feed in place (a favourite set, events deleted). */
    fun patchEvents(f: (RecordedEvent) -> RecordedEvent?) {
        _events.update { s -> s.copy(days = s.days.map { d -> d.copy(events = d.events?.mapNotNull(f)) }) }
    }

    /** The Events page's camera filter (null = all cameras). */
    var eventsCamera by androidx.compose.runtime.mutableStateOf<String?>(null)

    /** Whether the events page is on screen (only then is today's list kept fresh). */
    @Volatile var eventsWatched = false

    /**
     * Cameras that record 24/7 (serial → true), the same answer for the home card's buttons and the player's view.
     * The camera's own setting where the cloud reports it (param 3103, `continuousRecording`); else learned from the
     * HomeBase: whether it holds any 24/7 footage for the camera (probed once a day, and whenever a player loads a
     * day's ranges). Compose state, so cards and the player follow when it's learned.
     */

    /** Whether a camera records 24/7 (false while unknown). */
    fun recordsContinuously(sn: String): Boolean = continuous[sn] ?: false

    /** Seen by a player: this camera has (`true`) or lacks 24/7 footage. Its own setting, if reported, still wins. */
    fun learnContinuous(sn: String, has: Boolean) {
        settings.setContinuous(sn, has)
        if (explicitContinuous(device(sn)) == null) continuous[sn] = has
    }

    private fun explicitContinuous(d: Device?): Boolean? = d?.props?.get("continuousRecording") as? Boolean

    private fun applyContinuous(cams: List<Device>) {
        for (d in cams) (explicitContinuous(d) ?: settings.continuous(d.sn)?.first)?.let { continuous[d.sn] = it }
    }

    /**
     * For cameras that don't report the setting: ask the HomeBase (read-only range query, one camera at a time) for
     * the last two days' 24/7 footage, at most once a day per camera, after the cards' pictures.
     */
    private fun probeContinuous(cams: List<Device>) {
        probeJob?.cancel()
        val todo = cams.filter { d ->
            explicitContinuous(d) == null &&
                (settings.continuous(d.sn)?.second?.let { System.currentTimeMillis() - it > 20 * 3600_000L } ?: true)
        }
        if (todo.isEmpty()) return
        probeJob = viewModelScope.launch {
            delay(8_000)
            for (d in todo) {
                while (playerOpen || !foreground) delay(5_000)
                val now = System.currentTimeMillis() / 1000
                val r = try {
                    backend.continuousRanges(d.sn, now - 2 * 86400, now)
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (e: Exception) {
                    android.util.Log.w("eufy-app", "24/7 probe for ${d.sn.takeLast(4)} failed: ${scrubIds(e.message ?: e.toString())}")
                    continue
                }
                android.util.Log.d("eufy-app", "24/7 probe ${d.sn.takeLast(4)}: ${r.size} ranges")
                learnContinuous(d.sn, r.isNotEmpty())
            }
        }
    }

    /** Draw the home screen as last seen (devices + pictures from disk) while the live data loads. */
    private fun showCached() {
        val devices = cache.devices() ?: return
        dev.eufyfix.core.api.HomeTime.setFrom(devices) // the house's clock before anything works out a day
        val sorted = devices.sortedBy { it.name.lowercase() }
        _home.update { it.copy(cameras = sorted.filter { d -> d.kind == DeviceKind.CAMERA }, others = sorted.filter { d -> d.kind != DeviceKind.CAMERA }) }
        applyContinuous(sorted.filter { it.kind == DeviceKind.CAMERA })
        viewModelScope.launch {
            for (d in sorted.filter { it.kind == DeviceKind.CAMERA }) launch(Dispatchers.Default) {
                val (jpeg, at) = cache.picture(d.sn) ?: return@launch
                val bmp = decodeCard(jpeg) ?: return@launch
                _home.update { if (it.pictures.containsKey(d.sn)) it else it.copy(pictures = it.pictures + (d.sn to CardPicture(bmp.asImageBitmap(), at))) }
            }
        }
    }

    /** The app came to the front: reconnect early, retry pictures that failed, freshen a stale events list. */
    fun onForeground() {
        android.util.Log.d("eufy-app", "foreground (was ${if (foreground) "foreground" else "background"})")
        if (foreground) return
        foreground = true
        (backend as? dev.eufyfix.core.direct.DirectBackend)?.resume()
        if (_auth.value?.let { it is AuthState.SignedIn } != false) {
            viewModelScope.launch {
                // Back after a while (the process lives on behind the notification service, for days): the list,
                // on/off states and card pictures are re-read; loadPicture skips a picture that hasn't changed.
                if (homeAt > 0 && System.currentTimeMillis() - homeAt > 5 * 60_000) refresh(quiet = true)
                else for (sn in pictureFailed.toList()) launch { loadPicture(sn) }
                if (eventsWatched && System.currentTimeMillis() - eventsAt > 60_000) loadEvents()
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
        clearEvents()
        startBackend()
    }

    /** Resume the saved session first, or ask to sign in. */
    private fun startBackend() {
        val a = Backends.auth(getApplication()) ?: return
        authApi = a
        _auth.value = AuthState.Working
        viewModelScope.launch {
            // Off the main thread: resuming decrypts the saved session (Keystore) and may touch the network.
            val st = runCatching { withContext(Dispatchers.IO) { a.resume() } }.getOrElse { AuthState.Failed(it.message ?: it.toString()) }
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
            dev.eufyfix.app.push.Alerts.sync(getApplication())
        }
    }

    /**
     * A fresh password sign-in. It starts from a new [EufyAuth], so nothing from an earlier attempt carries over (the
     * login caches the server region it estimated from the country; a retry with another country must estimate
     * again). Only the country is remembered, for the next sign-in; never the email or password.
     */
    fun signIn(email: String, password: String, country: String) {
        if (_auth.value is AuthState.Working) return
        settings.signInCountry = country
        Backends.auth(getApplication())?.let { authApi = it }
        authStep { it.signIn(email, password, country) }
    }

    /** Leave a captcha / verification-code step and go back to the email and password (drops the pending login). */
    fun restartSignIn() {
        if (_auth.value is AuthState.Working || _auth.value is AuthState.SignedIn) return
        Backends.auth(getApplication())?.let { authApi = it }
        _auth.value = AuthState.SignedOut
    }

    fun captcha(answer: String) = authStep { it.captcha(answer) }
    fun verify(code: String) = authStep { it.verify(code) }

    fun signOut() = viewModelScope.launch {
        dropSession()
        _auth.value = AuthState.SignedOut
    }

    /** eufy rejected the token (another sign-in took this slot, a password change): back to sign-in, with a reason. */
    private fun sessionExpired(why: String) = viewModelScope.launch {
        android.util.Log.w("eufy-app", "session rejected: $why")
        dropSession()
        _auth.value = AuthState.Failed("eufy signed this phone out. Sign in again.")
    }

    private suspend fun dropSession() {
        settings.notifyEnabled = false
        dev.eufyfix.app.push.Alerts.forget(getApplication())
        runCatching { authApi?.signOut() }
        // Drop the backend holding the old session, so the next sign-in starts clean.
        runCatching { backend.close() }
        backend = Backends.create(getApplication(), settings)
        pictureFailed.clear()
        cache.clear()
        clearEvents()
        eventPics.evictAll()
        withContext(Dispatchers.IO) {
            eventDir.listFiles()?.forEach { it.delete() }
            runCatching { Backends.remoteKeyStore(getApplication()).clear() }
        }
        homeAt = 0L
        _home.value = HomeState()
    }

    private fun authStep(step: suspend (EufyAuth) -> AuthState) {
        val a = authApi ?: return
        _auth.value = AuthState.Working
        viewModelScope.launch { onAuth(runCatching { step(a) }.getOrElse { AuthState.Failed(it.message ?: it.toString()) }) }
    }

    /** When the device list was last read (0: not yet). */
    private var homeAt = 0L

    /** `quiet`: a background freshen (coming back to the app): no spinner, and a failure keeps what's shown. */
    fun refresh(quiet: Boolean = false) {
        refreshJob?.cancel()
        refreshJob = viewModelScope.launch {
            if (!quiet) _home.update { it.copy(loading = true, error = null) }
            val devices = try {
                backend.devices(refresh = true)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e // a newer refresh replaced this one; it reports for itself
            } catch (e: dev.eufyfix.core.direct.SessionExpiredException) {
                _home.update { it.copy(loading = false) }
                sessionExpired(e.message ?: "token rejected")
                return@launch
            } catch (e: Exception) {
                _home.update { if (quiet && it.cameras.isNotEmpty()) it.copy(loading = false) else it.copy(loading = false, error = e.message ?: e.toString()) }
                return@launch
            }
            homeAt = System.currentTimeMillis()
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
            applyContinuous(sorted.filter { it.kind == DeviceKind.CAMERA })
            probeContinuous(sorted.filter { it.kind == DeviceKind.CAMERA })
            if (eventsWatched) loadEvents()
            if (settings.notifyEnabled) refreshPeople(sorted.filter { it.kind == DeviceKind.CAMERA })
        }
    }

    fun device(sn: String): Device? = _home.value.cameras.firstOrNull { it.sn == sn } ?: _home.value.others.firstOrNull { it.sn == sn }

    suspend fun loadPicture(sn: String, live: Boolean = false, retry: Boolean = true) {
        val pic = try {
            if (live) backend.snapshot(sn) else backend.latestPicture(sn)
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            android.util.Log.w("eufy-app", "picture for ${sn.takeLast(4)} failed: ${scrubIds(e.message ?: e.toString())}")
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

    /** Cameras being switched on/off right now: serial → the state asked for. */
    val powerPending = androidx.compose.runtime.mutableStateMapOf<String, Boolean>()

    /**
     * Switch a camera on/off: only ever from the user's tap on its card. Runs here rather than in the card, so
     * scrolling the card away doesn't drop the station's answer. `done` gets null once the station confirmed it.
     */
    fun setPower(sn: String, on: Boolean, done: (Throwable?) -> Unit) {
        if (sn in powerPending) return
        powerPending[sn] = on
        viewModelScope.launch {
            val err = try {
                backend.setProperty(sn, "enabled", on)
                // The backend shows the confirmed state until the cloud list catches up.
                runCatching { updateDevices(backend.devices(refresh = false)) }
                null
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                android.util.Log.w("eufy-app", "switching ${sn.takeLast(4)} ${if (on) "on" else "off"} failed: ${scrubIds(e.message ?: e.toString())}")
                e
            } finally {
                powerPending -= sn
            }
            done(err)
            // Re-read the list a little later (the HomeBase reports the change to the cloud in its own time); after a
            // failure too, as the camera may have switched even though its answer didn't come through.
            delay(if (err == null) 6_000 else 3_000)
            runCatching { updateDevices(backend.devices(refresh = true)) }
        }
    }

    /** Rename a camera: only ever from the user's rename on its page. `done(null)` once the HomeBase confirmed it. */
    fun renameDevice(sn: String, name: String, done: (Throwable?) -> Unit) {
        viewModelScope.launch {
            val err = try {
                backend.renameDevice(sn, name)
                runCatching { updateDevices(backend.devices(refresh = false)) }
                null
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                android.util.Log.w("eufy-app", "renaming ${sn.takeLast(4)} failed: ${scrubIds(e.message ?: e.toString())}")
                e
            }
            done(err)
            // The cloud takes the new name in its own time: read the list again a little later.
            delay(5_000)
            runCatching { updateDevices(backend.devices(refresh = true)) }
        }
    }

    /** Take a new device list without the full refresh (no pictures, no loading state). */
    private suspend fun updateDevices(devices: List<Device>) {
        val sorted = devices.sortedBy { it.name.lowercase() }
        _home.update {
            it.copy(
                cameras = sorted.filter { d -> d.kind == DeviceKind.CAMERA },
                others = sorted.filter { d -> d.kind != DeviceKind.CAMERA },
            )
        }
        withContext(Dispatchers.IO) { cache.saveDevices(sorted) }
    }

    /**
     * `day` given: start the events feed over at that day (it lands at the top of the page). `day` null: freshen the
     * feed's top day in place (the rest stays, the scroll position too), or start the feed if there is none yet, or
     * move it on to today after midnight.
     */
    fun loadEvents(day: LocalDate? = null) {
        val now = dev.eufyfix.core.api.HomeTime.today()
        val st = _events.value
        if (day == null && st.days.isNotEmpty() && !(st.followsToday && st.start != now)) {
            retryEventsDay(st.start)
            return
        }
        val d = minOf(day ?: if (st.followsToday) now else st.start, now)
        eventsJob.cancel()
        eventsJob = kotlinx.coroutines.SupervisorJob(viewModelScope.coroutineContext[Job])
        val gen = ++eventsGen
        _events.value = EventsState(start = d, days = listOf(EventsDay(d, loading = true)), generation = gen, followsToday = d == now)
        viewModelScope.launch(eventsJob) { fetchEventsDay(gen, d) }
    }

    /**
     * Add the next older day to the feed. One day at a time (the HomeBase answers one database read at a time):
     * nothing happens while a day is loading, after a day failed (it has its own retry), or once the feed is full.
     */
    fun loadOlderEvents() {
        val st = _events.value
        val last = st.days.lastOrNull() ?: return
        if (st.end || st.days.any { it.loading } || last.events == null) return
        if (st.days.size >= EVENTS_MAX_DAYS) {
            _events.update { if (it.generation == st.generation) it.copy(end = true) else it }
            return
        }
        val d = last.day.minusDays(1)
        _events.update { if (it.generation == st.generation) it.copy(days = it.days + EventsDay(d, loading = true)) else it }
        viewModelScope.launch(eventsJob) { fetchEventsDay(st.generation, d) }
    }

    /** Load one of the feed's days again (its error's retry; the top day for a refresh). Its old list stays up meanwhile. */
    fun retryEventsDay(day: LocalDate) {
        val st = _events.value
        val cur = st.days.firstOrNull { it.day == day } ?: return
        if (cur.loading) return
        _events.update { s ->
            if (s.generation != st.generation) s
            else s.copy(days = s.days.map { if (it.day == day) it.copy(loading = true, error = null) else it })
        }
        viewModelScope.launch(eventsJob) { fetchEventsDay(st.generation, day) }
    }

    private fun clearEvents() {
        eventsJob.cancel()
        eventsJob = kotlinx.coroutines.SupervisorJob(viewModelScope.coroutineContext[Job])
        _events.value = EventsState(generation = ++eventsGen)
    }

    /** Every camera's events for a day, into the feed of generation `gen` (dropped if the feed started over). */
    private suspend fun fetchEventsDay(gen: Int, d: LocalDate) {
        // Right after launch the device list may still be on its way.
        val cams = kotlinx.coroutines.withTimeoutOrNull(30_000) { home.first { it.cameras.isNotEmpty() || !it.loading } }?.cameras.orEmpty()
        val results = kotlinx.coroutines.coroutineScope {
            cams.map { c -> async { runCatching { backend.events(c.sn, d.toString()) } } }.awaitAll()
        }
        kotlinx.coroutines.currentCoroutineContext().ensureActive()
        val ok = results.mapNotNull { it.getOrNull() }
        val failed = results.firstNotNullOfOrNull { it.exceptionOrNull() }
        if (ok.isEmpty() && failed != null) {
            android.util.Log.w("eufy-app", "events for $d failed: ${scrubIds(failed.message ?: failed.toString())}")
            _events.update { s ->
                if (s.generation != gen) s
                else s.copy(days = s.days.map { if (it.day == d) it.copy(loading = false, error = failed.message ?: failed.toString()) else it })
            }
            return
        }
        val list = ok.flatten().distinctBy { it.sn + it.id }.sortedByDescending { it.start }
        _events.update { s ->
            if (s.generation != gen) return@update s
            if (d == s.start) eventsAt = System.currentTimeMillis()
            // An event must not show under two days (the list's keys have to be unique).
            val elsewhere = HashSet<String>()
            for (o in s.days) if (o.day != d) o.events?.forEach { elsewhere += it.sn + it.id }
            val mine = if (elsewhere.isEmpty()) list else list.filter { it.sn + it.id !in elsewhere }
            s.copy(days = s.days.map { if (it.day == d) it.copy(events = mine, loading = false, error = null) else it })
        }
    }

    fun cachedEventPicture(e: RecordedEvent): ImageBitmap? = eventPics.get("${e.sn}_${e.id}")

    /** An event's picture, at list size: memory, else disk, else the HomeBase (then kept on disk). */
    suspend fun eventPicture(e: RecordedEvent): ImageBitmap? {
        val key = "${e.sn}_${e.id}"
        eventPics.get(key)?.let { return it }
        val f = java.io.File(eventDir, "$key.jpg")
        val jpeg = withContext(Dispatchers.IO) { if (f.exists()) runCatching { f.readBytes() }.getOrNull() else null }
            ?: (try { backend.eventPicture(e.sn, e.id) } catch (c: kotlinx.coroutines.CancellationException) { throw c } catch (_: Exception) { null }
                ?.jpeg ?: return null).also { bytes ->
                withContext(Dispatchers.IO) {
                    runCatching {
                        eventDir.mkdirs()
                        val tmp = java.io.File(eventDir, "$key.tmp")
                        tmp.writeBytes(bytes)
                        tmp.renameTo(f)
                    }
                }
            }
        val bmp = withContext(Dispatchers.Default) { decodeCard(jpeg, targetWidth = 480, ptzLens = true) } ?: return null
        return bmp.asImageBitmap().also { eventPics.put(key, it) }
    }

    /** Keep the newest 500 event pictures on disk. */
    private fun trimEventPictures() {
        val files = eventDir.listFiles()?.sortedByDescending { it.lastModified() } ?: return
        files.drop(500).forEach { it.delete() }
    }

    override fun onCleared() {
        runCatching { connectivity?.unregisterNetworkCallback(networkCallback) }
        runCatching { backend.close() }
    }

    companion object {
        /**
         * Decode a card or event picture at about the size it's shown. A stacked dual-lens picture (wide lens over PTZ
         * lens, [LensView.stacked]) is cropped to one lens without decoding the rest: the wide lens (top half) for a
         * card, the PTZ lens (bottom half) with `ptzLens` (event pictures).
         */
        fun decodeCard(jpeg: ByteArray, targetWidth: Int = 1080, ptzLens: Boolean = false): Bitmap? {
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
            return if (LensView.stacked(w, h)) {
                val dec = if (Build.VERSION.SDK_INT >= 31) BitmapRegionDecoder.newInstance(jpeg, 0, jpeg.size) else @Suppress("DEPRECATION") BitmapRegionDecoder.newInstance(jpeg, 0, jpeg.size, false)
                dec?.decodeRegion(if (ptzLens) Rect(0, h / 2, w, h) else Rect(0, 0, w, h / 2), opts).also { dec?.recycle() }
            } else BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size, opts)
        }
    }
}

/** Persistent app settings. */
class Settings(context: Context) {
    private val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    var muted: Boolean
        get() = prefs.getBoolean("muted", false)
        set(v) = prefs.edit().putBoolean("muted", v).apply()

    fun lensView(sn: String): String = prefs.getString("lens.$sn", "both") ?: "both"
    fun setLensView(sn: String, v: String) = prefs.edit().putString("lens.$sn", v).apply()

    /** The PTZ zoom last set from this phone (the camera doesn't report it). */
    fun ptzZoom(sn: String): Int = prefs.getInt("ptzZoom.$sn", 1)
    fun setPtzZoom(sn: String, v: Int) = prefs.edit().putInt("ptzZoom.$sn", v).apply()

    var playbackSpeed: Int
        get() = prefs.getInt("pbSpeed", 1)
        set(v) = prefs.edit().putInt("pbSpeed", v).apply()

    /** Clips (cameras without 24/7): play the next one when one ends. */
    /** When a clip has played to its end: "next" (the next clip in the list), "loop" (it again) or "stop". */
    var clipEnd: String
        get() = prefs.getString("clipEnd", null) ?: "next"
        set(v) = prefs.edit().putString("clipEnd", v).apply()

    /** Learned from the HomeBase: whether a camera has 24/7 footage, and when that was seen (ms); null = never checked. */
    fun continuous(sn: String): Pair<Boolean, Long>? {
        val v = prefs.getString("cont.$sn", null)?.split(':') ?: return null
        return Pair(v.getOrNull(0) == "1", v.getOrNull(1)?.toLongOrNull() ?: 0L)
    }

    fun setContinuous(sn: String, has: Boolean) =
        prefs.edit().putString("cont.$sn", "${if (has) 1 else 0}:${System.currentTimeMillis()}").apply()

    /** Event notifications on (the push connection runs while this is set). */
    var notifyEnabled: Boolean
        get() = prefs.getBoolean("notify", false)
        set(v) = prefs.edit().putBoolean("notify", v).apply()

    /** Event kinds turned off for notifications ("person", "ring", "vehicle", "pet", "motion", "sound", "package", "other"). */
    var notifyOffKinds: Set<String>
        get() = prefs.getStringSet("notifyOffKinds", emptySet()) ?: emptySet()
        set(v) = prefs.edit().putStringSet("notifyOffKinds", v).apply()

    /** Notifications carry the event's picture (off: text only, the default on a phone). */
    var notifyPicture: Boolean
        get() = prefs.getBoolean("notifyPicture", false)
        set(v) = prefs.edit().putBoolean("notifyPicture", v).apply()

    fun notifyKind(kind: String): Boolean {
        val group = when (kind) { "stranger" -> "person"; "crying" -> "sound"; "alarm" -> "ring"; else -> kind }
        return group !in notifyOffKinds
    }

    /** Cameras whose events don't notify (serial numbers). */
    var notifyMutedCameras: Set<String>
        get() = prefs.getStringSet("notifyMuted", emptySet()) ?: emptySet()
        set(v) = prefs.edit().putStringSet("notifyMuted", v).apply()

    /** PTZ cameras turned away from home from this phone (PlayerController.ptzAway). */
    var ptzAwayCameras: Set<String>
        get() = prefs.getStringSet("ptzAway", emptySet()) ?: emptySet()
        set(v) = prefs.edit().putStringSet("ptzAway", v).apply()

    /** The PTZ aim crosshair's look (CrosshairStyle name). */
    var crosshair: String
        // (A new key: the default became Brackets, and this resets anyone still on the old default to it.)
        get() = prefs.getString("crosshairStyle", "BRACKETS") ?: "BRACKETS"
        set(v) = prefs.edit().putString("crosshairStyle", v).apply()

    /** The home screen's camera order (serial numbers), as arranged by dragging; empty = by name. */
    /** The country picked at the last sign-in (ISO 3166-1 alpha-2), preferred over a detected one next time. */
    var signInCountry: String?
        get() = prefs.getString("signInCountry", null)
        set(v) = prefs.edit().putString("signInCountry", v).apply()

    var cameraOrder: List<String>
        get() = prefs.getString("cameraOrder", "")?.split(',')?.filter { it.isNotBlank() } ?: emptyList()
        set(v) = prefs.edit().putString("cameraOrder", v.joinToString(",")).apply()

    /** The "Other devices" order on the home screen (serials); empty = HomeBases first, then by kind and name. */
    var otherOrder: List<String>
        get() = prefs.getString("otherOrder", "")?.split(',')?.filter { it.isNotBlank() } ?: emptyList()
        set(v) = prefs.edit().putString("otherOrder", v.joinToString(",")).apply()
}
