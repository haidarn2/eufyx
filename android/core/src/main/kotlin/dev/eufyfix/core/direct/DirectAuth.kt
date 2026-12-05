package dev.eufyfix.core.direct

import dev.eufyfix.core.api.AuthState
import dev.eufyfix.core.api.EufyAuth
import dev.eufyfix.core.api.SessionStore

/**
 * Sign-in state on top of [EufyCloud]. [resume] adopts a stored session (same JSON as the Node server's
 * `.eufy-session.json`) with no network; [signIn]/[captcha]/[verify] run the SDK's password login (estimate_domain →
 * key exchange → /passport/login with the ECDH-encrypted password, captcha 100032/100033, emailed code) and save the
 * new session through the store. A [DirectBackend] built on the same store picks the session up.
 */
class DirectAuth(private val store: SessionStore, private val log: (String) -> Unit = {}) : EufyAuth {
    private val cloud = EufyCloud(store, log)
    private var email: String? = null
    private var password: String? = null
    private var country: String = "US"
    private var captchaId: String? = null

    override suspend fun resume(): AuthState {
        val s = store.loadSession() ?: return AuthState.SignedOut
        return if (s.isUsable()) AuthState.SignedIn(email) else AuthState.SignedOut
    }

    override suspend fun signIn(email: String, password: String, country: String): AuthState {
        this.email = email; this.password = password; this.country = country.uppercase()
        return run { cloud.login(email, password, this.country) }
    }

    override suspend fun captcha(answer: String): AuthState {
        val e = email ?: return AuthState.Failed("sign in first")
        return run { cloud.login(e, password ?: "", country, captchaId = captchaId, answer = answer) }
    }

    override suspend fun verify(code: String): AuthState {
        val e = email ?: return AuthState.Failed("sign in first")
        return run { cloud.login(e, password ?: "", country, verifyCode = code) }
    }

    override suspend fun signOut() {
        password = null
        cloud.clearSession()
    }

    private suspend fun run(step: suspend () -> LoginResult): AuthState = try {
        when (val r = step()) {
            is LoginResult.Ok -> { password = null; AuthState.SignedIn(email) }
            is LoginResult.Captcha -> {
                captchaId = r.captchaId
                val img = r.imageDataUrl?.substringAfter("base64,", r.imageDataUrl)?.let { base64Lenient(it) } ?: ByteArray(0)
                AuthState.NeedCaptcha(img, r.retry)
            }
            LoginResult.TwoFactor -> AuthState.NeedCode("email")
        }
    } catch (e: Exception) {
        log("[auth] sign-in failed: ${e.message}")
        AuthState.Failed(e.message ?: e.toString())
    }
}
