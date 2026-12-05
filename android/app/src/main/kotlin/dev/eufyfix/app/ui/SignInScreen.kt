package dev.eufyfix.app.ui

import android.graphics.BitmapFactory
import android.util.Patterns
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.KeyboardActionHandler
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.maxLength
import androidx.compose.foundation.text.input.then
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextFieldColors
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalAutofillManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.AuthState
import kotlinx.coroutines.delay

private enum class Step { Splash, Credentials, Captcha, Code }

/**
 * Which step the screen shows. `Working` and `Failed` keep the current step (a wrong code stays on the code step), so
 * only the states that ask for something move it; the first state (resuming a saved session) shows a splash.
 */
private class StepTracker {
    var step = Step.Splash
    var captcha: AuthState.NeedCaptcha? = null
    var code: AuthState.NeedCode? = null

    fun next(s: AuthState): Step {
        step = when (s) {
            AuthState.SignedOut -> Step.Credentials
            is AuthState.NeedCaptcha -> { captcha = s; Step.Captcha }
            is AuthState.NeedCode -> { code = s; Step.Code }
            is AuthState.Failed -> if (step == Step.Splash) Step.Credentials else step
            AuthState.Working, is AuthState.SignedIn -> step
        }
        return step
    }
}

private val FieldBorder = Color(0xFF2E3440)
/** No field fill: the outlined field cuts a notch for its floating label, which only blends in over the card colour. */
private val FieldFill = Color.Transparent
private val CardShape = RoundedCornerShape(18.dp)
private val FieldShape = RoundedCornerShape(12.dp)

/**
 * Signing in to eufy: email, password and country, then a captcha or a one-time code if eufy asks. The password is
 * held only in this screen's memory (and the core's, until the login finishes); it's never logged or saved.
 */
@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class)
@Composable
fun SignInScreen(model: AppModel, state: AuthState) {
    val context = LocalContext.current
    val locale = LocalConfiguration.current.locales[0]
    val focus = LocalFocusManager.current
    val autofill = LocalAutofillManager.current

    val tracker = remember { StepTracker() }
    val step = tracker.next(state)
    val working = state is AuthState.Working

    val email = remember { TextFieldState() }
    val password = remember { TextFieldState() }
    val answer = remember { TextFieldState() }
    val code = remember { TextFieldState() }
    var showPassword by remember { mutableStateOf(false) }
    var emailInvalid by remember { mutableStateOf(false) }

    // Country: the last one used here, else a guess from the SIM / network / locale.
    val detected = remember { Countries.candidates(context) }
    val saved = remember { model.settings.signInCountry?.uppercase()?.takeIf(Countries::isValid) }
    var countryCode by remember { mutableStateOf(saved ?: detected.firstOrNull()?.first ?: "US") }
    var countrySource by remember {
        mutableStateOf(if (saved != null) CountrySource.LAST_USED else detected.firstOrNull()?.second)
    }
    var picking by remember { mutableStateOf(false) }
    val country = remember(countryCode, locale) { Countries.find(countryCode, locale) ?: Country(countryCode, countryCode, countryCode) }

    val passwordFocus = remember { FocusRequester() }
    val emailFocus = remember { FocusRequester() }
    val submitView = remember { BringIntoViewRequester() }

    fun submitCredentials() {
        if (working) return
        val e = email.text.toString().trim()
        if (e.isEmpty() || password.text.isEmpty()) return
        if (!Patterns.EMAIL_ADDRESS.matcher(e).matches()) {
            emailInvalid = true
            emailFocus.requestFocus()
            return
        }
        focus.clearFocus()
        autofill?.commit() // offer to save the login in the user's password manager (their choice; we keep nothing)
        model.signIn(e, password.text.toString(), countryCode)
    }

    fun submitCaptcha() {
        val a = answer.text.toString().trim()
        if (working || a.isEmpty()) return
        focus.clearFocus()
        model.captcha(a)
        answer.clearText()
    }

    fun submitCode() {
        val c = code.text.toString()
        if (working || c.length < 4) return
        focus.clearFocus()
        model.verify(c)
    }

    fun startOver() {
        if (working) return
        password.clearText(); answer.clearText(); code.clearText()
        model.restartSignIn()
    }

    // Past the email + password, the screen doesn't need the password any more (going back means typing it again).
    LaunchedEffect(step) {
        if (step == Step.Captcha || step == Step.Code) password.clearText()
        if (step != Step.Code) code.clearText()
    }
    DisposableEffect(Unit) { onDispose { password.clearText() } }
    BackHandler(enabled = (step == Step.Captcha || step == Step.Code) && !working) { startOver() }

    // Keep the button (and a little space under it: see the requester's padding) above the keyboard when it opens,
    // if there's room for it and the field being typed in (not on a landscape phone, where the field matters more).
    val imeVisible = WindowInsets.isImeVisible
    val roomy = remember { mutableStateOf(true) }
    LaunchedEffect(imeVisible, step) {
        if (imeVisible) { delay(300); if (roomy.value) runCatching { submitView.bringIntoView() } }
    }

    val failure = (state as? AuthState.Failed)?.message?.let { friendlyError(it, step) }

    Box(Modifier.fillMaxSize().background(C.bg)) {
        BoxWithConstraints(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) {
            val wide = maxWidth >= 700.dp && maxWidth > maxHeight * 1.15f
            val minHeight = maxHeight
            roomy.value = maxHeight >= 340.dp
            Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
                Box(
                    Modifier.fillMaxWidth().heightIn(min = minHeight).padding(horizontal = 20.dp, vertical = 24.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    if (step == Step.Splash) {
                        Column(horizontalAlignment = Alignment.CenterHorizontally) {
                            Brand(center = true, subtitle = null)
                            Spacer(Modifier.height(28.dp))
                            CircularProgressIndicator(Modifier.size(26.dp), color = C.muted, strokeWidth = 2.dp)
                        }
                        return@Box
                    }
                    val card: @Composable () -> Unit = {
                        Column(
                            Modifier.widthIn(max = 440.dp).fillMaxWidth().clip(CardShape).background(C.panel).border(1.dp, C.line, CardShape)
                                .padding(start = 20.dp, end = 20.dp, top = 22.dp, bottom = 10.dp),
                        ) {
                            when (step) {
                                Step.Captcha -> CaptchaStep(
                                    tracker.captcha, answer, working, failure,
                                    submitView, onSubmit = ::submitCaptcha, onBack = ::startOver,
                                )
                                Step.Code -> CodeStep(
                                    tracker.code, code, working, failure,
                                    submitView, onSubmit = ::submitCode, onBack = ::startOver,
                                )
                                else -> CredentialsStep(
                                    email = email, password = password, emailInvalid = emailInvalid,
                                    onEmailEdited = { emailInvalid = false },
                                    showPassword = showPassword, onTogglePassword = { showPassword = !showPassword },
                                    country = country, countrySource = countrySource, onPickCountry = { picking = true },
                                    working = working, failure = failure,
                                    emailFocus = emailFocus, passwordFocus = passwordFocus, submitView = submitView,
                                    onSubmit = ::submitCredentials,
                                )
                            }
                        }
                    }
                    if (wide) {
                        Row(
                            Modifier.widthIn(max = 920.dp).fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(40.dp),
                        ) {
                            Column(Modifier.weight(1f)) {
                                Brand(center = false, subtitle = "Your eufy cameras, live and recorded, without the eufy app.")
                                Spacer(Modifier.height(22.dp))
                                PrivacyNote(TextAlign.Start)
                            }
                            Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) { card() }
                        }
                    } else {
                        Column(Modifier.widthIn(max = 440.dp).fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                            Brand(center = true, subtitle = "Sign in with your eufy account")
                            Spacer(Modifier.height(24.dp))
                            card()
                            Spacer(Modifier.height(18.dp))
                            PrivacyNote(TextAlign.Center)
                        }
                    }
                }
            }
        }
    }

    if (picking) {
        val suggestions = remember(detected, saved, countryCode) {
            (listOfNotNull(saved, countryCode) + detected.map { it.first }).distinct()
        }
        CountryPicker(
            selected = countryCode, suggested = suggestions,
            onPick = { countryCode = it; countrySource = null; picking = false },
            onDismiss = { picking = false },
        )
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Steps

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CredentialsStep(
    email: TextFieldState, password: TextFieldState, emailInvalid: Boolean, onEmailEdited: () -> Unit,
    showPassword: Boolean, onTogglePassword: () -> Unit,
    country: Country, countrySource: CountrySource?, onPickCountry: () -> Unit,
    working: Boolean, failure: Failure?,
    emailFocus: FocusRequester, passwordFocus: FocusRequester, submitView: BringIntoViewRequester,
    onSubmit: () -> Unit,
) {
    StepTitle("Sign in", null)
    Spacer(Modifier.height(18.dp))
    LaunchedEffect(email.text) { onEmailEdited() }
    OutlinedTextField(
        state = email,
        modifier = Modifier.fillMaxWidth().focusRequester(emailFocus).semantics { contentType = ContentType.EmailAddress + ContentType.Username },
        enabled = !working,
        label = { Text("Email") },
        leadingIcon = { Icon(Ic.mail, null, modifier = Modifier.size(20.dp)) },
        isError = emailInvalid,
        supportingText = if (emailInvalid) ({ Text("Enter a valid email address") }) else null,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email, imeAction = ImeAction.Next, autoCorrectEnabled = false, capitalization = KeyboardCapitalization.None),
        onKeyboardAction = KeyboardActionHandler { passwordFocus.requestFocus() },
        lineLimits = TextFieldLineLimits.SingleLine,
        shape = FieldShape,
        colors = fieldColors(),
    )
    Spacer(Modifier.height(12.dp))
    OutlinedSecureTextField(
        state = password,
        modifier = Modifier.fillMaxWidth().focusRequester(passwordFocus).semantics { contentType = ContentType.Password },
        enabled = !working,
        label = { Text("Password") },
        leadingIcon = { Icon(Ic.lock, null, modifier = Modifier.size(20.dp)) },
        trailingIcon = {
            IconButton(onClick = onTogglePassword, enabled = !working) {
                Icon(if (showPassword) Ic.eyeOff else Ic.eye, if (showPassword) "Hide password" else "Show password", modifier = Modifier.size(20.dp))
            }
        },
        textObfuscationMode = if (showPassword) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
        onKeyboardAction = KeyboardActionHandler { onSubmit() },
        shape = FieldShape,
        colors = fieldColors(),
    )
    Spacer(Modifier.height(12.dp))
    CountryField(country, countrySource, enabled = !working, onClick = onPickCountry)
    Text(
        "Use the country your eufy account was registered in; it picks eufy's server region.",
        color = C.muted, fontSize = 12.sp, lineHeight = 16.sp, modifier = Modifier.padding(start = 4.dp, top = 6.dp),
    )
    failure?.let { Spacer(Modifier.height(14.dp)); ErrorBanner(it) }
    Spacer(Modifier.height(18.dp))
    PrimaryButton(
        "Sign in", busyText = "Signing in…",
        enabled = email.text.isNotBlank() && password.text.isNotEmpty(), busy = working,
        modifier = Modifier.bringIntoViewRequester(submitView).padding(bottom = 12.dp), onClick = onSubmit,
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CaptchaStep(
    captcha: AuthState.NeedCaptcha?, answer: TextFieldState, working: Boolean, failure: Failure?,
    submitView: BringIntoViewRequester, onSubmit: () -> Unit, onBack: () -> Unit,
) {
    StepTitle("Security check", onBack.takeIf { !working })
    Spacer(Modifier.height(6.dp))
    val retry = captcha?.retry == true
    Text(
        if (retry) "That wasn't right. Try this one." else "eufy wants to be sure you're not a robot. Type the characters in the picture.",
        color = if (retry) C.bad else C.muted, fontSize = 13.5.sp, lineHeight = 19.sp,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
    Spacer(Modifier.height(14.dp))
    val image = captcha?.image
    val bmp = remember(image) { image?.takeIf { it.isNotEmpty() }?.let { BitmapFactory.decodeByteArray(it, 0, it.size)?.asImageBitmap() } }
    Box(
        Modifier.fillMaxWidth().height(88.dp).clip(FieldShape).background(Color.White).padding(8.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (bmp != null) Image(bmp, "Captcha picture", contentScale = ContentScale.Fit, modifier = Modifier.fillMaxSize())
        else Text("The picture didn't load. Go back and sign in again.", color = Color(0xFF555B66), fontSize = 13.sp, textAlign = TextAlign.Center)
    }
    Spacer(Modifier.height(14.dp))
    val focusRequester = remember { FocusRequester() }
    LaunchedEffect(captcha) { if (captcha != null) runCatching { focusRequester.requestFocus() } }
    OutlinedTextField(
        state = answer,
        modifier = Modifier.fillMaxWidth().focusRequester(focusRequester),
        enabled = !working,
        label = { Text("Characters") },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii, imeAction = ImeAction.Done, autoCorrectEnabled = false, capitalization = KeyboardCapitalization.None),
        onKeyboardAction = KeyboardActionHandler { onSubmit() },
        lineLimits = TextFieldLineLimits.SingleLine,
        shape = FieldShape,
        colors = fieldColors(),
    )
    failure?.let { Spacer(Modifier.height(14.dp)); ErrorBanner(it) }
    Spacer(Modifier.height(18.dp))
    PrimaryButton("Continue", "Checking…", enabled = answer.text.isNotBlank(), busy = working, modifier = Modifier.bringIntoViewRequester(submitView).padding(bottom = 12.dp), onClick = onSubmit)
    SecondaryButton("Use a different account", enabled = !working, onClick = onBack)
}

/** Digits only (spaces and dashes in a pasted code are dropped), at most 8. */
private val CodeInput = InputTransformation {
    val digits = asCharSequence().filter { it.isDigit() }
    if (digits.length != length) replace(0, length, digits)
}.then(InputTransformation.maxLength(8))

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CodeStep(
    need: AuthState.NeedCode?, code: TextFieldState, working: Boolean, failure: Failure?,
    submitView: BringIntoViewRequester, onSubmit: () -> Unit, onBack: () -> Unit,
) {
    val method = need?.method
    val byEmail = method == null || method.equals("email", ignoreCase = true)
    StepTitle(if (byEmail) "Check your email" else "Enter the code", onBack.takeIf { !working })
    Spacer(Modifier.height(6.dp))
    Text(
        if (byEmail) "eufy sent a verification code to your account's email address. Enter it below."
        else "eufy sent a verification code by $method. Enter it below.",
        color = C.muted, fontSize = 13.5.sp, lineHeight = 19.sp,
    )
    Spacer(Modifier.height(16.dp))
    val focusRequester = remember { FocusRequester() }
    LaunchedEffect(need) { if (need != null) runCatching { focusRequester.requestFocus() } }
    OutlinedTextField(
        state = code,
        modifier = Modifier.fillMaxWidth().focusRequester(focusRequester).semantics { contentType = ContentType.SmsOtpCode },
        enabled = !working,
        label = { Text("Verification code") },
        textStyle = TextStyle(fontSize = 22.sp, letterSpacing = 6.sp, fontFamily = FontFamily.Monospace, fontWeight = FontWeight.Medium, textAlign = TextAlign.Center),
        inputTransformation = CodeInput,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword, imeAction = ImeAction.Done, autoCorrectEnabled = false),
        onKeyboardAction = KeyboardActionHandler { onSubmit() },
        lineLimits = TextFieldLineLimits.SingleLine,
        shape = FieldShape,
        colors = fieldColors(),
    )
    Text(
        "Can't find it? Check your spam folder. Codes expire after a few minutes; to get a new one, start over.",
        color = C.muted, fontSize = 12.sp, lineHeight = 16.sp, modifier = Modifier.padding(start = 4.dp, top = 6.dp),
    )
    failure?.let { Spacer(Modifier.height(14.dp)); ErrorBanner(it) }
    Spacer(Modifier.height(18.dp))
    PrimaryButton("Verify", "Verifying…", enabled = code.text.length >= 4, busy = working, modifier = Modifier.bringIntoViewRequester(submitView).padding(bottom = 12.dp), onClick = onSubmit)
    SecondaryButton("Use a different account", enabled = !working, onClick = onBack)
}

// ---------------------------------------------------------------------------------------------------------------
// Pieces

/** The app mark from the home screen's top bar (gradient rounded square, home icon), larger. */
@Composable
private fun Brand(center: Boolean, subtitle: String?) {
    Column(horizontalAlignment = if (center) Alignment.CenterHorizontally else Alignment.Start) {
        Box(
            Modifier.size(60.dp).clip(RoundedCornerShape(18.dp)).background(Brush.linearGradient(listOf(Color(0xFF5B9BFF), Color(0xFF3A6FE0)))),
            contentAlignment = Alignment.Center,
        ) { Icon(Ic.home, null, tint = Color.White, modifier = Modifier.size(34.dp)) }
        Spacer(Modifier.height(14.dp))
        Text("eufy-fix", color = C.text, fontSize = 26.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.3).sp, modifier = Modifier.semantics { heading() })
        if (subtitle != null) {
            Text(
                subtitle, color = C.muted, fontSize = 14.5.sp, lineHeight = 20.sp,
                textAlign = if (center) TextAlign.Center else TextAlign.Start, modifier = Modifier.padding(top = 4.dp),
            )
        }
    }
}

@Composable
private fun PrivacyNote(align: TextAlign) {
    Row(verticalAlignment = Alignment.Top, modifier = Modifier.widthIn(max = 420.dp)) {
        Icon(Ic.lock, null, tint = C.muted, modifier = Modifier.padding(top = 1.dp).size(14.dp))
        Spacer(Modifier.width(8.dp))
        Text(
            "Your password goes straight from this device to eufy and is never stored. The session is kept encrypted on this device.",
            color = C.muted, fontSize = 12.sp, lineHeight = 17.sp, textAlign = align,
        )
    }
}

@Composable
private fun StepTitle(title: String, onBack: (() -> Unit)?) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (onBack != null) {
            Box(
                Modifier.padding(end = 10.dp).size(34.dp).clip(RoundedCornerShape(10.dp)).background(C.panel2)
                    .clickable(onClickLabel = "Back to sign in", role = Role.Button, onClick = onBack),
                contentAlignment = Alignment.Center,
            ) { Icon(Ic.back, "Back", tint = C.text, modifier = Modifier.size(18.dp)) }
        }
        Text(title, color = C.text, fontSize = 19.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.semantics { heading() })
    }
}

/** The country, shown like a text field; opens the [CountryPicker]. */
@Composable
private fun CountryField(country: Country, source: CountrySource?, enabled: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 58.dp).clip(FieldShape).background(FieldFill).border(1.dp, FieldBorder, FieldShape)
            .clickable(enabled = enabled, role = Role.DropdownList, onClickLabel = "Change country", onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(country.flag, fontSize = 24.sp)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text("Country / region", color = C.muted, fontSize = 12.sp)
            Text(
                country.name, color = if (enabled) C.text else C.muted, fontSize = 15.5.sp,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
        val tag = when (source) {
            CountrySource.LAST_USED -> "Last used"
            CountrySource.SIM, CountrySource.NETWORK, CountrySource.LOCALE -> "Detected"
            else -> null
        }
        if (tag != null) {
            Text(
                tag, color = C.accent, fontSize = 11.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(start = 8.dp).clip(RoundedCornerShape(6.dp)).background(C.accent.copy(alpha = 0.14f))
                    .padding(horizontal = 7.dp, vertical = 3.dp),
            )
        }
        Text(country.code, color = C.muted, fontSize = 13.sp, fontWeight = FontWeight.Medium, modifier = Modifier.padding(start = 10.dp))
        Icon(Ic.down, null, tint = C.muted, modifier = Modifier.padding(start = 6.dp).size(18.dp))
    }
}

/** A searchable list of countries (type a name or code), suggestions first. */
@Composable
private fun CountryPicker(selected: String, suggested: List<String>, onPick: (String) -> Unit, onDismiss: () -> Unit) {
    val locale = LocalConfiguration.current.locales[0]
    val query = remember { TextFieldState() }
    val q = query.text.toString()
    val results = remember(q, locale) { Countries.search(q, locale) }
    val suggestions = remember(suggested, locale) { suggested.mapNotNull { Countries.find(it, locale) } }
    val searchFocus = remember { FocusRequester() }
    LaunchedEffect(Unit) { delay(100); runCatching { searchFocus.requestFocus() } }

    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(
            Modifier.fillMaxSize()
                .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onDismiss)
                .windowInsetsPadding(WindowInsets.safeDrawing).padding(16.dp),
            contentAlignment = Alignment.Center,
        ) {
            Column(
                Modifier.widthIn(max = 480.dp).fillMaxWidth().heightIn(max = 640.dp).clip(CardShape).background(C.panel).border(1.dp, C.line, CardShape)
                    .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) { /* keep taps inside */ },
            ) {
                Row(Modifier.padding(start = 20.dp, end = 8.dp, top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text("Country / region", color = C.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f).semantics { heading() })
                    IconButton(onClick = onDismiss) { Icon(Ic.close, "Close", tint = C.muted, modifier = Modifier.size(20.dp)) }
                }
                OutlinedTextField(
                    state = query,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(top = 4.dp, bottom = 10.dp).focusRequester(searchFocus),
                    placeholder = { Text("Search by name or code") },
                    leadingIcon = { Icon(Ic.search, null, modifier = Modifier.size(20.dp)) },
                    trailingIcon = if (q.isNotEmpty()) ({
                        IconButton(onClick = { query.clearText() }) { Icon(Ic.close, "Clear search", modifier = Modifier.size(18.dp)) }
                    }) else null,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done, autoCorrectEnabled = false, capitalization = KeyboardCapitalization.Words),
                    onKeyboardAction = KeyboardActionHandler { results.firstOrNull()?.let { onPick(it.code) } },
                    lineLimits = TextFieldLineLimits.SingleLine,
                    shape = FieldShape,
                    colors = fieldColors(),
                )
                Box(Modifier.fillMaxWidth().height(1.dp).background(C.line))
                LazyColumn(Modifier.weight(1f, fill = false)) {
                    if (q.isBlank() && suggestions.isNotEmpty()) {
                        item(key = "h-suggested") { ListHeader("Suggested") }
                        items(suggestions, key = { "s-" + it.code }) { c -> CountryRow(c, c.code == selected) { onPick(c.code) } }
                        item(key = "h-all") { ListHeader("All countries") }
                    }
                    items(results, key = { "a-" + it.code }) { c -> CountryRow(c, c.code == selected) { onPick(c.code) } }
                    if (results.isEmpty()) {
                        item(key = "none") {
                            Text(
                                "No country matches “${q.trim()}”.", color = C.muted, fontSize = 14.sp,
                                modifier = Modifier.fillMaxWidth().padding(24.dp), textAlign = TextAlign.Center,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ListHeader(text: String) {
    Text(
        text.uppercase(), color = C.muted, fontSize = 11.5.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 0.8.sp,
        modifier = Modifier.fillMaxWidth().padding(start = 20.dp, top = 14.dp, bottom = 6.dp).semantics { heading() },
    )
}

@Composable
private fun CountryRow(c: Country, selected: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(if (selected) C.accent.copy(alpha = 0.10f) else Color.Transparent)
            .clickable(role = Role.Button, onClick = onClick).padding(horizontal = 20.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(c.flag, fontSize = 22.sp)
        Spacer(Modifier.width(14.dp))
        Text(c.name, color = C.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        Text(c.code, color = C.muted, fontSize = 13.sp, modifier = Modifier.padding(start = 10.dp))
        Box(Modifier.padding(start = 10.dp).size(18.dp), contentAlignment = Alignment.Center) {
            if (selected) Icon(Ic.check, "Selected", tint = C.accent, modifier = Modifier.size(18.dp))
        }
    }
}

private class Failure(val title: String, val detail: String?)

/** A readable message for a failed step; eufy's own words (if any) underneath. */
private fun friendlyError(raw: String, step: Step): Failure {
    val m = raw.lowercase()
    // "/passport/login failed (200/26006): <eufy's message>" -> "<eufy's message>"
    val eufy = raw.substringAfter("): ", "").trim().takeIf { it.isNotEmpty() && it.lowercase() != "null" }
    return when {
        listOf("unable to resolve host", "unknownhost", "failed to connect", "timeout", "timed out", "network is unreachable", "connection reset", "connection abort", "no address associated")
            .any { it in m } -> Failure("Couldn't reach eufy. Check the internet connection and try again.", null)
        listOf("too many", "frequent", "too often", "try again later", "locked").any { it in m } ->
            Failure("eufy is refusing sign-ins for now after too many attempts. Wait a few minutes and try again.", eufy)
        step == Step.Code -> Failure("That code didn't work. Check it and try again, or start over to get a new one.", eufy)
        step == Step.Captcha -> Failure("The captcha couldn't be checked. Try again, or start over.", eufy ?: raw)
        listOf("not exist", "not registered", "no account", "not found").any { it in m } ->
            Failure("No eufy account was found for that email in this region. Check the email, and that the country is the one the account was registered in.", eufy)
        listOf("password", "incorrect", "wrong", "invalid").any { it in m } ->
            Failure("The email or password isn't right.", eufy)
        else -> Failure("Sign-in didn't work.", eufy ?: raw)
    }
}

@Composable
private fun ErrorBanner(f: Failure) {
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(C.bad.copy(alpha = 0.12f))
            .border(1.dp, C.bad.copy(alpha = 0.35f), RoundedCornerShape(12.dp)).padding(horizontal = 14.dp, vertical = 11.dp)
            .semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
    ) {
        Text(f.title, color = Color(0xFFFFB4AE), fontSize = 13.5.sp, lineHeight = 19.sp, fontWeight = FontWeight.Medium)
        if (f.detail != null && f.detail != f.title) {
            Text("eufy says: ${f.detail}", color = C.muted, fontSize = 12.sp, lineHeight = 16.sp, modifier = Modifier.padding(top = 3.dp))
        }
    }
}

@Composable
private fun PrimaryButton(text: String, busyText: String, enabled: Boolean, busy: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val active = enabled && !busy
    Box(
        modifier.fillMaxWidth().heightIn(min = 50.dp).clip(RoundedCornerShape(12.dp))
            .background(if (busy) C.accent.copy(alpha = 0.6f) else if (enabled) C.accent else C.panel2)
            .clickable(enabled = active, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (busy) {
                CircularProgressIndicator(Modifier.size(18.dp), color = Color.White, strokeWidth = 2.dp)
                Spacer(Modifier.width(10.dp))
            }
            Text(
                if (busy) busyText else text, color = if (enabled || busy) Color.White else C.muted,
                fontWeight = FontWeight.SemiBold, fontSize = 15.sp,
            )
        }
    }
}

@Composable
private fun SecondaryButton(text: String, enabled: Boolean, onClick: () -> Unit) {
    Box(
        Modifier.fillMaxWidth().heightIn(min = 44.dp).clip(RoundedCornerShape(12.dp)).clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Text(text, color = if (enabled) C.accent else C.muted, fontWeight = FontWeight.Medium, fontSize = 14.sp) }
}

@Composable
private fun fieldColors(): TextFieldColors = OutlinedTextFieldDefaults.colors(
    focusedTextColor = C.text, unfocusedTextColor = C.text, disabledTextColor = C.muted, errorTextColor = C.text,
    focusedContainerColor = FieldFill, unfocusedContainerColor = FieldFill, disabledContainerColor = FieldFill, errorContainerColor = FieldFill,
    cursorColor = C.accent, errorCursorColor = C.bad,
    focusedBorderColor = C.accent, unfocusedBorderColor = FieldBorder, disabledBorderColor = C.line, errorBorderColor = C.bad,
    focusedLeadingIconColor = C.text, unfocusedLeadingIconColor = C.muted, disabledLeadingIconColor = C.muted, errorLeadingIconColor = C.bad,
    focusedTrailingIconColor = C.text, unfocusedTrailingIconColor = C.muted, disabledTrailingIconColor = C.muted, errorTrailingIconColor = C.text,
    focusedLabelColor = C.accent, unfocusedLabelColor = C.muted, disabledLabelColor = C.muted, errorLabelColor = C.bad,
    focusedPlaceholderColor = C.muted, unfocusedPlaceholderColor = C.muted,
    focusedSupportingTextColor = C.muted, unfocusedSupportingTextColor = C.muted, errorSupportingTextColor = C.bad,
)
