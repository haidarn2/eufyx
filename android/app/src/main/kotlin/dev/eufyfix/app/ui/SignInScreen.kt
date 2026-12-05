package dev.eufyfix.app.ui

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.AuthState

/** Signing in to eufy for the native mode: email + password, then a captcha or a one-time code if asked. */
@Composable
fun SignInScreen(model: AppModel, state: AuthState, onSettings: () -> Unit) {
    var email by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var country by remember { mutableStateOf("US") }
    var answer by remember { mutableStateOf("") }
    val working = state is AuthState.Working

    Column(
        Modifier.fillMaxSize().background(C.bg).windowInsetsPadding(WindowInsets.safeDrawing).imePadding().verticalScroll(rememberScrollState()).padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(Modifier.widthIn(max = 420.dp).fillMaxWidth()) {
            Spacer(Modifier.height(32.dp))
            Text("Sign in to eufy", style = androidx.compose.material3.MaterialTheme.typography.titleLarge, color = C.text)
            Text(
                "Your password goes only to eufy's servers, from this phone. The session is kept encrypted on the phone.",
                color = C.muted, fontSize = 13.sp, modifier = Modifier.padding(top = 6.dp, bottom = 20.dp),
            )
            when (state) {
                is AuthState.NeedCaptcha -> {
                    Text(if (state.retry) "That wasn't right; try this one." else "eufy wants a captcha.", color = C.text)
                    val bmp = remember(state.image) { BitmapFactory.decodeByteArray(state.image, 0, state.image.size)?.asImageBitmap() }
                    bmp?.let { Image(it, "Captcha", modifier = Modifier.padding(vertical = 12.dp).clip(RoundedCornerShape(6.dp)).background(Color.White)) }
                    OutlinedTextField(answer, { answer = it }, label = { Text("Characters") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    Spacer(Modifier.height(14.dp))
                    PrimaryButton("Continue", enabled = answer.isNotBlank() && !working) { model.captcha(answer.trim()); answer = "" }
                }
                is AuthState.NeedCode -> {
                    Text("A verification code was sent${state.method?.let { " by $it" } ?: ""}.", color = C.text)
                    Spacer(Modifier.height(10.dp))
                    OutlinedTextField(answer, { answer = it }, label = { Text("Code") }, singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), modifier = Modifier.fillMaxWidth())
                    Spacer(Modifier.height(14.dp))
                    PrimaryButton("Verify", enabled = answer.isNotBlank() && !working) { model.verify(answer.trim()); answer = "" }
                }
                else -> {
                    OutlinedTextField(email, { email = it }, label = { Text("Email") }, singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email), modifier = Modifier.fillMaxWidth())
                    Spacer(Modifier.height(10.dp))
                    OutlinedTextField(password, { password = it }, label = { Text("Password") }, singleLine = true, visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password), modifier = Modifier.fillMaxWidth())
                    Spacer(Modifier.height(10.dp))
                    OutlinedTextField(country, { country = it.uppercase().take(2) }, label = { Text("Country") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    Spacer(Modifier.height(16.dp))
                    PrimaryButton("Sign in", enabled = email.isNotBlank() && password.isNotBlank() && !working) { model.signIn(email.trim(), password, country) }
                }
            }
            if (working) CircularProgressIndicator(Modifier.padding(top = 16.dp), color = C.muted, strokeWidth = 2.dp)
            if (state is AuthState.Failed) Text(state.message, color = C.bad, fontSize = 13.sp, modifier = Modifier.padding(top = 14.dp))
            Spacer(Modifier.height(28.dp))
            Text("Use the eufy-fix server instead", color = C.accent, fontSize = 13.sp, modifier = Modifier.clickable(onClick = onSettings))
        }
    }
}

@Composable
private fun PrimaryButton(text: String, enabled: Boolean, onClick: () -> Unit) {
    Text(
        text,
        color = Color.White,
        fontWeight = FontWeight.SemiBold,
        modifier = Modifier.clip(RoundedCornerShape(10.dp)).background(if (enabled) C.accent else C.panel2).border(0.dp, Color.Transparent, RoundedCornerShape(10.dp))
            .clickable(enabled = enabled, onClick = onClick).padding(horizontal = 22.dp, vertical = 11.dp),
    )
}
