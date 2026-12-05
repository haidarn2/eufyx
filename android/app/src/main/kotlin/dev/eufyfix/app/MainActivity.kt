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
import dev.eufyfix.app.ui.SettingsScreen
import dev.eufyfix.app.ui.SignInScreen
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.core.api.AuthState
import dev.eufyfix.core.api.RecordedEvent

private sealed interface Screen {
    data object Home : Screen
    data object Settings : Screen
    data class Player(val sn: String, val tab: String, val event: RecordedEvent?) : Screen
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
        if (model.settings.mode == "direct" && Build.VERSION.SDK_INT >= 37 &&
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
                if (a != null && a !is AuthState.SignedIn && screen != Screen.Settings) {
                    SignInScreen(model, a, onSettings = { screen = Screen.Settings })
                    return@EufyTheme
                }
                when (val s = screen) {
                    // Saved state (scroll positions, filters) outlives trips to the player and settings.
                    Screen.Home -> saved.SaveableStateProvider("main") {
                        dev.eufyfix.app.ui.MainTabs(
                            model, tab, onTab = { tab = it },
                            onOpen = { sn, t, ev -> screen = Screen.Player(sn, t, ev) },
                            onSettings = { screen = Screen.Settings },
                        )
                    }
                    Screen.Settings -> SettingsScreen(model) { screen = Screen.Home }
                    is Screen.Player -> PlayerScreen(
                        model, s.sn, s.tab, s.event, onClose = { screen = Screen.Home },
                        onEvents = { sn, day ->
                            model.eventsCamera = sn
                            model.loadEvents(day)
                            tab = "events"
                            screen = Screen.Home
                        },
                    )
                }
            }
        }
    }
}

private const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"
