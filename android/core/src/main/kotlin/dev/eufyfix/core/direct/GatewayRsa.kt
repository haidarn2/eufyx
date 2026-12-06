package dev.eufyfix.core.direct

import java.math.BigInteger
import java.security.KeyFactory
import java.security.interfaces.RSAPrivateKey
import java.security.spec.PKCS8EncodedKeySpec
import java.util.Base64

/**
 * The RSA form of the level-2 negotiation (SDK `deriveLevel2KeyFromRsaGatewayInfo`): a station that answers
 * CMD_GATEWAYINFO with a header version other than 8 sends its session key RSA-encrypted under the cloud cipher's
 * `private_key`. That key is a 16-byte AES-128-ECB key which seals 1350 SET_PAYLOAD envelopes only. Eufy's
 * HomeBase 3 never uses this (it answers v8 / ECC); a standalone device such as a lock may.
 */
internal object GatewayRsa {
    /** A PEM (PKCS#8 "PRIVATE KEY" or PKCS#1 "RSA PRIVATE KEY") or bare base64 PKCS#8 DER private key. */
    fun privateKey(text: String): RSAPrivateKey {
        val t = text.trim()
        val pkcs1 = t.contains("BEGIN RSA PRIVATE KEY")
        val b64 = t.lines().filterNot { it.startsWith("-----") }.joinToString("").replace(Regex("\\s"), "")
        val der = Base64.getDecoder().decode(b64)
        val pkcs8 = if (pkcs1) wrapPkcs1(der) else der
        return KeyFactory.getInstance("RSA").generatePrivate(PKCS8EncodedKeySpec(pkcs8)) as RSAPrivateKey
    }

    /** The 16-byte session key in the gateway info (after its 4-byte header); null when it doesn't open. */
    fun sessionKey(gw: ByteArray, key: RSAPrivateKey): ByteArray? {
        val len = (key.modulus.bitLength() + 7) / 8
        if (gw.size < 4 + len) return null
        val raw = Crypto.rsaRawDecrypt(key, gw, 4, len) ?: return null
        val block = if (raw.size >= len) raw.copyOfRange(raw.size - len, raw.size) else ByteArray(len - raw.size) + raw
        return unpadType2(block)
    }

    /** EME-PKCS1-v1_5 type 2: `00 02 <≥8 non-zero bytes> 00 <message>`; only a 16-byte message is a key. */
    fun unpadType2(block: ByteArray): ByteArray? {
        if (block.size < 11 || block[0] != 0.toByte() || block[1] != 2.toByte()) return null
        var sep = -1
        for (i in 2 until block.size) if (block[i] == 0.toByte()) { sep = i; break }
        if (sep < 10) return null
        val msg = block.copyOfRange(sep + 1, block.size)
        return msg.takeIf { it.size == 16 }
    }

    // PKCS#8 = SEQUENCE { INTEGER 0, SEQUENCE { OID rsaEncryption, NULL }, OCTET STRING { pkcs1 } }
    private val RSA_ALG_ID = "300d06092a864886f70d0101010500".unhex()

    private fun derLength(n: Int): ByteArray = when {
        n < 0x80 -> byteArrayOf(n.toByte())
        n < 0x100 -> byteArrayOf(0x81.toByte(), n.toByte())
        n < 0x10000 -> byteArrayOf(0x82.toByte(), (n shr 8).toByte(), n.toByte())
        else -> byteArrayOf(0x83.toByte(), (n shr 16).toByte(), (n shr 8).toByte(), n.toByte())
    }

    private fun tlv(tag: Int, body: ByteArray) = byteArrayOf(tag.toByte()) + derLength(body.size) + body

    fun wrapPkcs1(pkcs1: ByteArray): ByteArray {
        val version = tlv(0x02, BigInteger.ZERO.toByteArray())
        return tlv(0x30, version + RSA_ALG_ID + tlv(0x04, pkcs1))
    }
}
