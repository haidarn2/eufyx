package dev.eufyfix.app

import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import dev.eufyfix.app.ui.EufyTheme
import dev.eufyfix.app.ui.HomeScreen
import dev.eufyfix.app.ui.PlayerScreen
import dev.eufyfix.app.ui.SignInScreen
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.core.api.AuthState
import dev.eufyfix.core.api.RecordedEvent

private sealed interface Screen {
    data object Home : Screen
    /** `back`: where closing the player returns (home, or the HomeBase page it was opened from). `at`: start playback there (unix s). */
    data class Player(val sn: String, val tab: String, val event: RecordedEvent?, val at: Long? = null, val back: Screen = Home, val record: String? = null, val path: String? = null) : Screen
    data class HomeBase(val sn: String) : Screen
    /** A camera's page: everything known about it, and renaming it. */
    data class Camera(val sn: String) : Screen
    /** Live from several cameras at once (ui/GridScreen.kt). */
    data object Grid : Screen
    /** A smart lock: state, lock / unlock, auto-lock (ui/LockScreen.kt). */
    data class Lock(val sn: String) : Screen
    /** The faces the HomeBase knows (ui/PeopleScreen.kt). */
    data object People : Screen
}

class MainActivity : ComponentActivity() {
    private val model: AppModel by viewModels()

    /** A notification was tapped: the camera, and the moment (unix seconds) or live. */
    private class Opened(val sn: String, val at: Long?, val live: Boolean, val record: String?, val path: String?)
    private val opened = mutableStateOf<Opened?>(null)

    private fun takeIntent(i: android.content.Intent?) {
        val sn = i?.getStringExtra(EXTRA_SN) ?: return
        val at = i.getLongExtra(EXTRA_AT, 0L).takeIf { it > 0 }
        opened.value = Opened(sn, at, i.getBooleanExtra(EXTRA_LIVE, false), i.getStringExtra(EXTRA_RECORD), i.getStringExtra(EXTRA_PATH))
        i.removeExtra(EXTRA_SN)
    }

    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        takeIntent(intent)
    }

    private val notifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        model.settings.notifyEnabled = granted
        dev.eufyfix.app.push.Alerts.sync(this)
    }

    /** Turn event notifications on (asks for the notification permission first) or off. */
    fun setNotifications(on: Boolean) {
        if (on && Build.VERSION.SDK_INT >= 33 && checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            notifications.launch(android.Manifest.permission.POST_NOTIFICATIONS)
            return
        }
        model.settings.notifyEnabled = on
        dev.eufyfix.app.push.Alerts.sync(this)
    }

    companion object {
        const val EXTRA_SN = "sn"
        const val EXTRA_AT = "at"
        const val EXTRA_LIVE = "live"
        const val EXTRA_RECORD = "record"
        const val EXTRA_PATH = "path"
    }

    // Android 17+ only lets an app reach LAN devices (the HomeBase) once the user allows local network access.
    private val localNetwork = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) model.reconnect()
    }

    private val main = android.os.Handler(android.os.Looper.getMainLooper())
    private val goBackground = Runnable { model.onBackground() }

    override fun onStop() {
        super.onStop()
        // A fold/unfold stops and restarts the activity in a moment: only a real trip to the background drops the
        // HomeBase connections.
        if (!isChangingConfigurations) main.postDelayed(goBackground, dev.eufyfix.app.ui.BACKGROUND_GRACE_MS)
    }

    // Picture-in-picture for the player (see ui/Pip.kt).
    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        dev.eufyfix.app.ui.Pip.onUserLeaveHint(this)
    }

    override fun onPictureInPictureModeChanged(isInPictureInPictureMode: Boolean, newConfig: android.content.res.Configuration) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
        dev.eufyfix.app.ui.Pip.active = isInPictureInPictureMode
    }

    override fun onStart() {
        super.onStart()
        main.removeCallbacks(goBackground)
        model.onForeground()
        if (Build.VERSION.SDK_INT >= 37 &&
            checkSelfPermission(LOCAL_NETWORK) != PackageManager.PERMISSION_GRANTED
        ) localNetwork.launch(LOCAL_NETWORK)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // The app is always dark: light status/navigation icons even when the phone is in light mode.
        enableEdgeToEdge(
            statusBarStyle = androidx.activity.SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
            navigationBarStyle = androidx.activity.SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
        )
        if (savedInstanceState == null) takeIntent(intent)
        dev.eufyfix.app.push.Alerts.sync(this)
        Updates.maybeCheck(this)
        setContent {
            EufyTheme {
                // A new release found by the check at start: say so once (Settings has the button).
                val update by Updates.state.collectAsStateWithLifecycle()
                val ctx = androidx.compose.ui.platform.LocalContext.current
                androidx.compose.runtime.LaunchedEffect((update as? Updates.State.Available)?.release?.version) {
                    val u = update as? Updates.State.Available ?: return@LaunchedEffect
                    android.widget.Toast.makeText(ctx, "eufyX ${u.release.version} is available: update it in Settings", android.widget.Toast.LENGTH_LONG).show()
                }
                var screen by remember { mutableStateOf<Screen>(Screen.Home) }
                var tab by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf("cameras") }
                val saved = androidx.compose.runtime.saveable.rememberSaveableStateHolder()
                val auth by model.auth.collectAsStateWithLifecycle()
                val a = auth
                if (a != null && a !is AuthState.SignedIn) {
                    SignInScreen(model, a)
                    return@EufyTheme
                }
                opened.value?.let { o ->
                    opened.value = null
                    screen = if (o.live) Screen.Player(o.sn, "live", null) else Screen.Player(o.sn, "playback", null, o.at, record = o.record, path = o.path)
                }
                when (val s = screen) {
                    // Saved state (scroll positions, filters) outlives trips to the player and settings.
                    Screen.Home -> saved.SaveableStateProvider("main") {
                        dev.eufyfix.app.ui.MainTabs(
                            model, tab, onTab = { tab = it },
                            onOpen = { sn, t, ev ->
                                when (t) {
                                    "homebase" -> screen = Screen.HomeBase(sn)
                                    "lock" -> screen = Screen.Lock(sn)
                                    "people" -> screen = Screen.People
                                    "details" -> screen = Screen.Camera(sn)
                                    "grid" -> screen = Screen.Grid
                                    // A card's Events button: the Events page, today, this camera only.
                                    "events" -> {
                                        model.eventsCamera = sn
                                        // From the top of today (even if the feed was scrolled back to older days).
                                        model.loadEvents(dev.eufyfix.core.api.HomeTime.today())
                                        tab = "events"
                                    }
                                    else -> screen = Screen.Player(sn, t, ev)
                                }
                            },
                        )
                    }
                    // Keyed by the whole request: opening another camera or place (a notification tapped while the player is
                    // open) starts a fresh player, and the old one's work (and its coroutines) ends with it.
                    is Screen.Player -> androidx.compose.runtime.key(s.sn, s.tab, s.event?.id, s.at, s.record) {
                        PlayerScreen(
                            model, s.sn, s.tab, s.event, at = s.at, record = s.record, path = s.path, onClose = { screen = s.back },
                            onEvents = { sn, day ->
                                model.eventsCamera = sn
                                model.loadEvents(day)
                                tab = "events"
                                screen = Screen.Home
                            },
                        )
                    }
                    // Its scroll position outlives a trip to a camera's player and back.
                    is Screen.HomeBase -> saved.SaveableStateProvider("homebase:${s.sn}") {
                        dev.eufyfix.app.ui.HomeBaseScreen(
                            model, s.sn,
                            // Opened again later, it starts from the top.
                            onClose = { saved.removeState("homebase:${s.sn}"); screen = Screen.Home },
                            onOpenCamera = { cam, t -> screen = Screen.Player(cam, t, null, back = s) },
                        )
                    }
                    is Screen.Lock -> dev.eufyfix.app.ui.LockScreen(model, s.sn, onClose = { screen = Screen.Home })
                    Screen.People -> dev.eufyfix.app.ui.PeopleScreen(
                        model, onClose = { screen = Screen.Home; tab = "events" },
                        onPick = { p ->
                            // The Events page, filtered to them, from the day they were last seen.
                            model.eventsPerson = p
                            model.loadEvents(dev.eufyfix.app.ui.sightingDays(p).firstOrNull() ?: dev.eufyfix.core.api.HomeTime.today())
                            tab = "events"
                            screen = Screen.Home
                        },
                    )
                    Screen.Grid -> dev.eufyfix.app.ui.GridScreen(
                        model,
                        onOpen = { cam -> screen = Screen.Player(cam, "live", null, back = Screen.Grid) },
                        onClose = { screen = Screen.Home },
                    )
                    is Screen.Camera -> saved.SaveableStateProvider("camera:${s.sn}") {
                        dev.eufyfix.app.ui.CameraScreen(
                            model, s.sn,
                            onClose = { saved.removeState("camera:${s.sn}"); screen = Screen.Home },
                            onOpen = { t ->
                                when (t) {
                                    "homebase" -> s.sn.let { cam -> model.home.value.cameras.firstOrNull { it.sn == cam }?.stationSn }?.let { screen = Screen.HomeBase(it) }
                                    "events" -> {
                                        model.eventsCamera = s.sn
                                        model.loadEvents(dev.eufyfix.core.api.HomeTime.today())
                                        tab = "events"
                                        screen = Screen.Home
                                    }
                                    else -> screen = Screen.Player(s.sn, t, null, back = s)
                                }
                            },
                        )
                    }
                }
            }
        }
    }
}

private const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"
