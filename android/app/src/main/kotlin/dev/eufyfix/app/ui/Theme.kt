package dev.eufyfix.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

/** The web app's palette. */
object C {
    val bg = Color(0xFF0C0E12)
    val panel = Color(0xFF15181E)
    val panel2 = Color(0xFF20242D)
    val line = Color(0xFF222731)
    val text = Color(0xFFE7E9EE)
    val muted = Color(0xFF8A92A3)
    val accent = Color(0xFF4F8CFF)
    val ok = Color(0xFF2FBF71)
    val bad = Color(0xFFE5534B)
    val warn = Color(0xFFD9A33A)
    val person = Color(0xFF4F8CFF)
    val vehicle = Color(0xFFA78BFA)
    val pet = Color(0xFF34D399)
    val motion = Color(0xFF8A92A3)

    fun eventColor(type: String) = when (type) {
        "person" -> person
        "vehicle" -> vehicle
        "pet" -> pet
        else -> motion
    }
}

@Composable
fun EufyTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = C.accent,
            onPrimary = Color.White,
            background = C.bg,
            onBackground = C.text,
            surface = C.panel,
            onSurface = C.text,
            surfaceVariant = C.panel2,
            onSurfaceVariant = C.muted,
            outline = C.line,
            error = C.bad,
        ),
        typography = Typography(
            titleLarge = TextStyle(fontSize = 22.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.2).sp),
            titleMedium = TextStyle(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
            bodyMedium = TextStyle(fontSize = 14.sp),
            bodySmall = TextStyle(fontSize = 12.5.sp, color = C.muted),
            labelMedium = TextStyle(fontSize = 13.sp, fontWeight = FontWeight.SemiBold),
        ),
        content = content,
    )
}
