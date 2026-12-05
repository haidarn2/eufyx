package dev.eufyfix.core.direct

import java.math.BigInteger
import java.security.AlgorithmParameters
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.interfaces.ECPrivateKey
import java.security.interfaces.ECPublicKey
import java.security.interfaces.RSAPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPrivateKeySpec
import java.security.spec.ECPublicKeySpec
import java.security.spec.PKCS8EncodedKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.IvParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * The primitives the eufy cloud and P2P protocols use, on JDK/Android-only APIs (javax.crypto, java.security).
 * Ported from @mega-yfue/eufy-sdk 0.6.0 `core/crypto.js` and `p2p/codec.js` (Apache-2.0).
 */
internal object Crypto {
    val random = SecureRandom()

    fun randomBytes(n: Int): ByteArray = ByteArray(n).also { random.nextBytes(it) }

    fun md5Hex(s: String): String = MessageDigest.getInstance("MD5").digest(s.toByteArray()).hex()

    fun hmacSha256(key: ByteArray, vararg data: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        for (d in data) mac.update(d)
        return mac.doFinal()
    }

    private fun aesKey(key: ByteArray) = SecretKeySpec(key, "AES")

    fun aesCbcEncrypt(key: ByteArray, iv: ByteArray, plain: ByteArray, padding: Boolean = true): ByteArray =
        Cipher.getInstance(if (padding) "AES/CBC/PKCS5Padding" else "AES/CBC/NoPadding")
            .apply { init(Cipher.ENCRYPT_MODE, aesKey(key), IvParameterSpec(iv)) }.doFinal(plain)

    fun aesCbcDecrypt(key: ByteArray, iv: ByteArray, ct: ByteArray, off: Int = 0, len: Int = ct.size - off, padding: Boolean = true): ByteArray =
        Cipher.getInstance(if (padding) "AES/CBC/PKCS5Padding" else "AES/CBC/NoPadding")
            .apply { init(Cipher.DECRYPT_MODE, aesKey(key), IvParameterSpec(iv)) }.doFinal(ct, off, len)

    fun aesEcb(encrypt: Boolean, key: ByteArray, data: ByteArray, off: Int = 0, len: Int = data.size - off): ByteArray =
        Cipher.getInstance("AES/ECB/NoPadding")
            .apply { init(if (encrypt) Cipher.ENCRYPT_MODE else Cipher.DECRYPT_MODE, aesKey(key)) }.doFinal(data, off, len)

    /** Zero-pad to a whole number of 16-byte blocks (at least one), as the P2P level-1 layer does. */
    fun zeroPad16(data: ByteArray): ByteArray {
        val size = if (data.size < 16) 16 else (data.size + 15) / 16 * 16
        return data.copyOf(size)
    }

    /** AES-256-GCM seal with AAD; returns (tag, ciphertext). */
    fun gcmSeal(key: ByteArray, nonce: ByteArray, aad: ByteArray, plain: ByteArray): Pair<ByteArray, ByteArray> {
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE, aesKey(key), GCMParameterSpec(128, nonce))
        c.updateAAD(aad)
        val out = c.doFinal(plain)
        return out.copyOfRange(out.size - 16, out.size) to out.copyOfRange(0, out.size - 16)
    }

    /**
     * AES-256-GCM open where the tag is stored apart from the ciphertext (eufy puts it in front). Returns null on
     * an authentication failure. `cipher` may be reused across calls on one thread.
     */
    fun gcmOpen(
        key: ByteArray, nonce: ByteArray, nonceOff: Int, aad: ByteArray,
        tag: ByteArray, tagOff: Int, ct: ByteArray, ctOff: Int, ctLen: Int,
        cipher: Cipher = Cipher.getInstance("AES/GCM/NoPadding"),
    ): ByteArray? = try {
        cipher.init(Cipher.DECRYPT_MODE, aesKey(key), GCMParameterSpec(128, nonce, nonceOff, 12))
        cipher.updateAAD(aad)
        val out = ByteArray(ctLen)
        var n = cipher.update(ct, ctOff, ctLen, out, 0)
        n += cipher.doFinal(tag, tagOff, 16, out, n)
        if (n == out.size) out else out.copyOf(n)
    } catch (e: Exception) {
        null
    }

    // ---------------------------------------------------------------------------------------------
    // P-256

    val p256: ECParameterSpec by lazy {
        AlgorithmParameters.getInstance("EC").run {
            init(ECGenParameterSpec("secp256r1"))
            getParameterSpec(ECParameterSpec::class.java)
        }
    }

    class EcPair(val privateKey: ECPrivateKey, val publicKey: ECPublicKey) {
        /** Raw 32-byte private scalar. */
        val privateRaw: ByteArray get() = fixed32(privateKey.s)
        /** 65-byte uncompressed point (04 || X || Y). */
        val publicUncompressed: ByteArray get() = encodePoint(publicKey.w, false)
        val publicCompressed: ByteArray get() = encodePoint(publicKey.w, true)
    }

    fun generateEc(): EcPair {
        val g = KeyPairGenerator.getInstance("EC")
        g.initialize(ECGenParameterSpec("secp256r1"), random)
        val kp = g.generateKeyPair()
        return EcPair(kp.private as ECPrivateKey, kp.public as ECPublicKey)
    }

    fun ecPrivate(raw: ByteArray): ECPrivateKey =
        KeyFactory.getInstance("EC").generatePrivate(ECPrivateKeySpec(BigInteger(1, raw), p256)) as ECPrivateKey

    /** An EC private key from its bytes: a raw 32-byte scalar (any length ≤ 32 hex-decoded) or PKCS#8 DER. */
    fun ecPrivateFromHex(hex: String): ECPrivateKey {
        val b = hex.trim().unhex()
        return if (b.size <= 33) ecPrivate(b) else
            KeyFactory.getInstance("EC").generatePrivate(PKCS8EncodedKeySpec(b)) as ECPrivateKey
    }

    fun ecPublic(point: ByteArray, off: Int = 0, len: Int = point.size - off): ECPublicKey =
        KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(decodePoint(point, off, len), p256)) as ECPublicKey

    /** ECDH: the shared X coordinate, 32 bytes (what Node's `computeSecret` answers). */
    fun ecdh(priv: PrivateKey, peer: ECPublicKey): ByteArray {
        val ka = KeyAgreement.getInstance("ECDH")
        ka.init(priv)
        ka.doPhase(peer, true)
        val s = ka.generateSecret()
        return if (s.size == 32) s else fixed32(BigInteger(1, s))
    }

    fun fixed32(v: BigInteger): ByteArray {
        val b = v.toByteArray()
        return when {
            b.size == 32 -> b
            b.size > 32 -> b.copyOfRange(b.size - 32, b.size)
            else -> ByteArray(32 - b.size) + b
        }
    }

    fun encodePoint(w: ECPoint, compressed: Boolean): ByteArray {
        val x = fixed32(w.affineX)
        if (compressed) return byteArrayOf(if (w.affineY.testBit(0)) 3 else 2) + x
        return byteArrayOf(4) + x + fixed32(w.affineY)
    }

    private val P = BigInteger("ffffffff00000001000000000000000000000000ffffffffffffffffffffffff", 16)
    private val B = BigInteger("5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b", 16)

    /** SEC1 point: 04||X||Y, 02/03||X (decompressed: y² = x³ − 3x + b, p ≡ 3 mod 4), or a bare 64-byte X||Y. */
    fun decodePoint(b: ByteArray, off: Int = 0, len: Int = b.size - off): ECPoint {
        return when {
            len == 65 && b[off] == 4.toByte() ->
                ECPoint(BigInteger(1, b.copyOfRange(off + 1, off + 33)), BigInteger(1, b.copyOfRange(off + 33, off + 65)))
            len == 64 -> ECPoint(BigInteger(1, b.copyOfRange(off, off + 32)), BigInteger(1, b.copyOfRange(off + 32, off + 64)))
            len == 33 && (b[off] == 2.toByte() || b[off] == 3.toByte()) -> {
                val x = BigInteger(1, b.copyOfRange(off + 1, off + 33))
                val rhs = x.pow(3).subtract(x.multiply(BigInteger.valueOf(3))).add(B).mod(P)
                var y = rhs.modPow(P.add(BigInteger.ONE).shiftRight(2), P)
                if (y.testBit(0) != (b[off] == 3.toByte())) y = P.subtract(y)
                ECPoint(x, y)
            }
            else -> throw IllegalArgumentException("not a P-256 point ($len bytes)")
        }
    }

    // ---------------------------------------------------------------------------------------------
    // eufy ECIES (SDK `eufyKdf` / `eciesUnwrap` / `eciesWrap`)

    private val ECIES = "ECIES".toByteArray()

    fun eufyKdf(shared: ByteArray, outLen: Int): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        var t = ECIES
        while (out.size() < outLen) {
            t = hmacSha256(shared, t)
            out.write(hmacSha256(shared, t, ECIES))
        }
        return out.toByteArray().copyOf(outLen)
    }

    /**
     * Unwrap `[ephemeral pub 33][iv 16][ct 48][hmac 32?]` with our P-256 private key. `verifyHmac` checks
     * HMAC-SHA256(kdf[16..48], iv||ct); `pkcs7` strips a valid PKCS#7 pad. Null on any failure.
     */
    fun eciesUnwrap(env: ByteArray, off: Int, len: Int, priv: PrivateKey, verifyHmac: Boolean = false, pkcs7: Boolean = false): ByteArray? = try {
        val min = 33 + 16 + 48 + if (verifyHmac) 32 else 0
        if (len < min) null else {
            val shared = ecdh(priv, ecPublic(env, off, 33))
            val kdf = eufyKdf(shared, 48)
            var ok = true
            if (verifyHmac) {
                val mac = Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(kdf.copyOfRange(16, 48), "HmacSHA256")) }
                mac.update(env, off + 33, 64)
                val tag = mac.doFinal()
                var diff = 0
                for (i in 0 until 32) diff = diff or (tag[i].toInt() xor env[off + 97 + i].toInt())
                ok = diff == 0
            }
            if (!ok) null else {
                var full = aesCbcDecrypt(kdf.copyOfRange(0, 16), env.copyOfRange(off + 33, off + 49), env, off + 49, 48, padding = false)
                if (pkcs7) {
                    val pad = full[full.size - 1].toInt() and 0xff
                    if (pad in 1..16 && (full.size - pad until full.size).all { (full[it].toInt() and 0xff) == pad }) full = full.copyOf(full.size - pad)
                }
                full
            }
        }
    } catch (e: Exception) {
        null
    }

    fun eciesWrap(plain: ByteArray, peer: ECPublicKey, eph: EcPair = generateEc(), iv: ByteArray = randomBytes(16)): ByteArray {
        val kdf = eufyKdf(ecdh(eph.privateKey, peer), 48)
        val ct = aesCbcEncrypt(kdf.copyOfRange(0, 16), iv, plain)
        val tag = hmacSha256(kdf.copyOfRange(16, 48), iv, ct)
        return eph.publicCompressed + iv + ct + tag
    }

    // ---------------------------------------------------------------------------------------------
    // RSA (own-session cameras: the live start offers a 1024-bit modulus; frames carry a PKCS#1-wrapped key)

    class RsaPair(val privateKey: PrivateKey, val modulusHex: String)

    fun generateRsa1024(): RsaPair {
        val g = KeyPairGenerator.getInstance("RSA")
        g.initialize(1024, random)
        val kp = g.generateKeyPair()
        val n = (kp.public as RSAPublicKey).modulus.toByteArray().let { if (it[0] == 0.toByte()) it.copyOfRange(1, it.size) else it }
        return RsaPair(kp.private, n.hex())
    }

    fun rsaPkcs1Decrypt(priv: PrivateKey, data: ByteArray, off: Int, len: Int): ByteArray? = try {
        Cipher.getInstance("RSA/ECB/PKCS1Padding").apply { init(Cipher.DECRYPT_MODE, priv) }.doFinal(data, off, len)
    } catch (e: Exception) {
        null
    }

    /** Raw RSA (no padding), then an EME-PKCS1-v1_5 type-2 unpad; for the RSA gateway-info key. */
    fun rsaRawDecrypt(priv: PrivateKey, data: ByteArray, off: Int, len: Int): ByteArray? = try {
        Cipher.getInstance("RSA/ECB/NoPadding").apply { init(Cipher.DECRYPT_MODE, priv) }.doFinal(data, off, len)
    } catch (e: Exception) {
        null
    }
}
