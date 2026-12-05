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
    /** `back`: where closing the player returns (home, or the HomeBase page it was opened from). */
    data class Player(val sn: String, val tab: String, val event: RecordedEvent?, val back: Screen = Home) : Screen
    data class HomeBase(val sn: String) : Screen
}

class MainActivity : ComponentActivity() {
    private val model: AppModel by viewModels()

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
        enableEdgeToEdge()
        setContent {
            EufyTheme {
                var screen by remember { mutableStateOf<Screen>(Screen.Home) }
                var tab by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf("cameras") }
                val saved = androidx.compose.runtime.saveable.rememberSaveableStateHolder()
                val auth by model.auth.collectAsStateWithLifecycle()
                val a = auth
                if (a != null && a !is AuthState.SignedIn) {
                    SignInScreen(model, a)
                    return@EufyTheme
                }
                when (val s = screen) {
                    // Saved state (scroll positions, filters) outlives trips to the player and settings.
                    Screen.Home -> saved.SaveableStateProvider("main") {
                        dev.eufyfix.app.ui.MainTabs(
                            model, tab, onTab = { tab = it },
                            onOpen = { sn, t, ev -> screen = if (t == "homebase") Screen.HomeBase(sn) else Screen.Player(sn, t, ev) },
                        )
                    }
                    is Screen.Player -> PlayerScreen(
                        model, s.sn, s.tab, s.event, onClose = { screen = s.back },
                        onEvents = { sn, day ->
                            model.eventsCamera = sn
                            model.loadEvents(day)
                            tab = "events"
                            screen = Screen.Home
                        },
                    )
                    // Its scroll position outlives a trip to a camera's player and back.
                    is Screen.HomeBase -> saved.SaveableStateProvider("homebase:${s.sn}") {
                        dev.eufyfix.app.ui.HomeBaseScreen(
                            model, s.sn,
                            // Opened again later, it starts from the top.
                            onClose = { saved.removeState("homebase:${s.sn}"); screen = Screen.Home },
                            onOpenCamera = { cam, t -> screen = Screen.Player(cam, t, null, back = s) },
                        )
                    }
                }
            }
        }
    }
}

private const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"
