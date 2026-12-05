package dev.eufyfix.core.direct

import kotlinx.coroutines.sync.Mutex
import java.util.concurrent.ConcurrentHashMap

/**
 * P2P sessions per station: one long-lived control session (commands, database, 24/7, downloads) and short-lived
 * media sessions (one per live stream, like the SDK's `#live:<channel>` sessions for a T8030), plus the cloud cipher
 * keys the level-2 negotiation needs (cached: one `get_ciphers` call per cipher id).
 */
internal class Stations(
    private val cloud: EufyCloud,
    private val log: (String) -> Unit,
) {
    private val control = ConcurrentHashMap<String, P2PSession>()
    private val openLocks = ConcurrentHashMap<String, Mutex>()
    private val cipherCache = ConcurrentHashMap<Int, CipherKeys>()
    private val cipherLock = Mutex()

    class StationAddr(val sn: String, val p2pDid: String, val lanIp: String?, val adminUserId: String)

    private suspend fun cipherKeys(cipherId: Int, adminUserId: String, stationSn: String): CipherKeys? {
        cipherCache[cipherId]?.let { return it }
        return cipherLock.withLockCompat {
            cipherCache[cipherId] ?: run {
                val list = cloud.ciphers(listOf(cipherId), adminUserId, stationSn)
                var c = list.firstOrNull { it["cipher_id"].int == cipherId }
                if (c?.get("ecc_private_key") == null && list.firstOrNull()?.get("ecc_private_key") != null) c = list.first()
                val keys = c?.let { CipherKeys(it["ecc_private_key"].str, it["private_key"].str) }
                if (keys != null && (keys.ecc != null || keys.rsa != null)) cipherCache[cipherId] = keys
                keys
            }
        }
    }

    fun newSession(addr: StationAddr, label: String): P2PSession = P2PSession(
        stationSn = addr.sn,
        p2pDid = addr.p2pDid,
        localAddress = addr.lanIp,
        adminUserId = addr.adminUserId,
        resolveCipher = { id -> cipherKeys(id, addr.adminUserId, addr.sn) },
        log = log,
        label = label,
    )

    /** The station's control session, connected and (when the station offers one) holding its level-2 key. */
    suspend fun controlSession(addr: StationAddr): P2PSession {
        control[addr.sn]?.let { if (it.isConnected && it.pathAnswering) return it }
        val m = openLocks.getOrPut(addr.sn) { Mutex() }
        return m.withLockCompat {
            control[addr.sn]?.let { s ->
                if (s.isConnected && s.pathAnswering) return@withLockCompat s
                s.close()
                control.remove(addr.sn)
            }
            val t0 = System.currentTimeMillis()
            val s = newSession(addr, "${addr.sn.takeLast(4)}/ctl").start()
            try {
                s.awaitConnected()
                s.awaitLevel2(10_000)
            } catch (e: Exception) {
                s.close(); throw e
            }
            log("[stations] control session to ${addr.sn.takeLast(4)} ready in ${System.currentTimeMillis() - t0} ms (level-2: ${s.hasLevel2Key})")
            s.closeListeners += { control.remove(addr.sn, s) }
            control[addr.sn] = s
            s
        }
    }

    /** A dedicated session for one media stream. The caller closes it. */
    suspend fun mediaSession(addr: StationAddr, label: String): P2PSession {
        val s = newSession(addr, label).start()
        try {
            s.awaitConnected()
            if (!s.awaitLevel2(10_000)) throw StationKeyUnavailableException("no level-2 key from ${addr.sn}")
        } catch (e: Exception) {
            s.close(); throw e
        }
        return s
    }

    fun closeAll() {
        for (s in control.values) s.close()
        control.clear()
    }
}
