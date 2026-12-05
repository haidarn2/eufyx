package dev.eufyfix.app.backend

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import dev.eufyfix.core.api.SessionStore
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The eufy session (tokens, keys) on disk, encrypted with an AES-GCM key that lives in the Android
 * Keystore and never leaves it. File: filesDir/session.bin = [12-byte IV][ciphertext+tag].
 *
 * For testing, a plain `filesDir/session.import.json` (put there with `adb shell run-as`) is taken in
 * once, encrypted, and deleted.
 */
class KeystoreSessionStore(context: Context, private val name: String = "session.bin") : SessionStore {
    private val file = File(context.filesDir, name)
    private val import = File(context.filesDir, "session.import.json")

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    @Synchronized
    override fun load(): String? {
        if (import.exists()) {
            val text = runCatching { import.readText() }.getOrNull()
            import.delete()
            if (!text.isNullOrBlank()) save(text)
        }
        if (!file.exists()) return null
        return runCatching {
            val bytes = file.readBytes()
            val c = Cipher.getInstance("AES/GCM/NoPadding")
            c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, bytes, 0, 12))
            String(c.doFinal(bytes, 12, bytes.size - 12), Charsets.UTF_8)
        }.getOrNull()
    }

    @Synchronized
    override fun save(json: String) {
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE, key())
        val out = c.iv + c.doFinal(json.toByteArray(Charsets.UTF_8))
        val tmp = File(file.parentFile, "$name.tmp")
        tmp.writeBytes(out)
        tmp.renameTo(file)
    }

    @Synchronized
    override fun clear() {
        file.delete()
        import.delete()
    }

    private companion object {
        const val ALIAS = "eufy-session"
    }
}
