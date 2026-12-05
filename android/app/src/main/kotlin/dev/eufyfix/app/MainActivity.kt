package dev.eufyfix.app

import android.os.Bundle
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

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            EufyTheme {
                var screen by remember { mutableStateOf<Screen>(Screen.Home) }
                val auth by model.auth.collectAsStateWithLifecycle()
                val a = auth
                if (a != null && a !is AuthState.SignedIn && screen != Screen.Settings) {
                    SignInScreen(model, a, onSettings = { screen = Screen.Settings })
                    return@EufyTheme
                }
                when (val s = screen) {
                    Screen.Home -> HomeScreen(model, onOpen = { sn, tab, ev -> screen = Screen.Player(sn, tab, ev) }, onSettings = { screen = Screen.Settings })
                    Screen.Settings -> SettingsScreen(model) { screen = Screen.Home }
                    is Screen.Player -> PlayerScreen(model, s.sn, s.tab, s.event) { screen = Screen.Home }
                }
            }
        }
    }
}
