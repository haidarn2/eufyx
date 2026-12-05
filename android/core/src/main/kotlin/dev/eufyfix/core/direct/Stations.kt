package dev.eufyfix.core.direct

import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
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
    /** stationSn → the last failed control connect, reused for [FAILURE_REUSE_MS] instead of retrying at once. */
    private val lastFailure = ConcurrentHashMap<String, Pair<Long, Exception>>()
    private val cipherCache = ConcurrentHashMap<Int, CipherKeys>()
    /** stationSn -> how its latest connected session reached it ("LAN" | "direct" | "relay"). */
    private val paths = ConcurrentHashMap<String, String>()

    fun path(stationSn: String): String? = paths[stationSn]

    /** Every open session (control, spare, media), for the stats panel. */
    private val open = ConcurrentHashMap.newKeySet<P2PSession>()

    fun sessionsOf(stationSn: String): List<P2PSession> = open.filter { it.stationSn == stationSn && it.isConnected }

    private fun noteConnected(sn: String, s: P2PSession) {
        s.path?.let { paths[sn] = it }
        s.closeListeners += { if (control[sn]?.isConnected != true && spares[sn]?.session?.isConnected != true) paths.remove(sn) }
    }
    private val cipherLock = Mutex()

    /** `cloud`: how to reach the station from outside the LAN (null = LAN only). */
    class StationAddr(val sn: String, val p2pDid: String, val lanIp: String?, val adminUserId: String, val cloud: CloudLookup? = null)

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

    fun newSession(addr: StationAddr, label: String): P2PSession = newSessionRaw(addr, label).also { s ->
        open += s
        s.closeListeners += { open.remove(s) }
    }

    private fun newSessionRaw(addr: StationAddr, label: String): P2PSession = P2PSession(
        stationSn = addr.sn,
        p2pDid = addr.p2pDid,
        localAddress = addr.lanIp,
        adminUserId = addr.adminUserId,
        resolveCipher = { id -> cipherKeys(id, addr.adminUserId, addr.sn) },
        log = log,
        label = label,
        cloud = addr.cloud,
    )

    /** The station's control session, connected and (when the station offers one) holding its level-2 key. */
    suspend fun controlSession(addr: StationAddr): P2PSession {
        control[addr.sn]?.let { if (it.isConnected && it.pathAnswering) return it }
        val m = openLocks.getOrPut(addr.sn) { Mutex() }
        return m.withLockCompat {
            // Many callers (each camera's picture, the 24/7 query…) ask together; when the station can't be
            // reached, fail them all with the same error rather than each opening (and failing) a session.
            lastFailure[addr.sn]?.let { (at, e) -> if (System.currentTimeMillis() - at < FAILURE_REUSE_MS) throw e }
            control[addr.sn]?.let { s ->
                if (s.isConnected && s.pathAnswering) return@withLockCompat s
                s.close(if (s.isConnected) "replaced: the station stopped answering the heartbeat" else "replaced: not connected")
                control.remove(addr.sn)
            }
            val t0 = System.currentTimeMillis()
            val s = newSession(addr, "${addr.sn.takeLast(4)}/ctl").start()
            try {
                s.awaitConnected()
                s.awaitLevel2(10_000)
            } catch (e: Exception) {
                s.close(if (e is kotlinx.coroutines.CancellationException) "cancelled while connecting (caller went away)" else "control connect failed: ${e.message}")
                if (e !is kotlinx.coroutines.CancellationException) lastFailure[addr.sn] = System.currentTimeMillis() to e
                throw e
            }
            lastFailure.remove(addr.sn)
            noteConnected(addr.sn, s)
            log("[stations] control session to ${addr.sn.takeLast(4)} ready in ${System.currentTimeMillis() - t0} ms (level-2: ${s.hasLevel2Key})")
            s.closeListeners += { control.remove(addr.sn, s) }
            control[addr.sn] = s
            s
        }
    }

    private class Spare(val session: P2PSession, val at: Long)
    private val spares = ConcurrentHashMap<String, Spare>()
    private val scope = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.SupervisorJob() + kotlinx.coroutines.Dispatchers.IO)
    /** Keep one connected, keyed media session ready per station (cuts ~0.5 s off a live start). */
    @Volatile var keepSpare = true

    private suspend fun openMedia(addr: StationAddr, label: String): P2PSession {
        val s = newSession(addr, label).start()
        try {
            s.awaitConnected()
            if (!s.awaitLevel2(10_000)) throw StationKeyUnavailableException("no level-2 key from ${addr.sn}")
            noteConnected(addr.sn, s)
        } catch (e: Exception) {
            s.close(if (e is kotlinx.coroutines.CancellationException) "cancelled while connecting (caller went away)" else "media connect failed: ${e.message}")
            throw e
        }
        return s
    }

    /** A dedicated session for one media stream (a warm spare when one is ready). The caller closes it. */
    suspend fun mediaSession(addr: StationAddr, label: String): P2PSession {
        val spare = spares.remove(addr.sn)
        val s = if (spare != null && spare.session.isConnected && spare.session.hasLevel2Key && spare.session.pathAnswering &&
            System.currentTimeMillis() - spare.at < SPARE_TTL_MS) spare.session else {
            spare?.session?.close("spare session expired or unusable")
            openMedia(addr, label)
        }
        if (keepSpare) prepareSpare(addr)
        return s
    }

    /** Open a spare media session for the station in the background (no-op when one is ready). */
    fun prepareSpare(addr: StationAddr) {
        if (spares.containsKey(addr.sn)) return
        scope.launch {
            try {
                val s = openMedia(addr, "${addr.sn.takeLast(4)}/spare")
                val prev = spares.putIfAbsent(addr.sn, Spare(s, System.currentTimeMillis()))
                if (prev != null) s.close("a spare already exists")
                else {
                    kotlinx.coroutines.delay(SPARE_TTL_MS)
                    val cur = spares[addr.sn]
                    if (cur != null && cur.session === s && spares.remove(addr.sn, cur)) s.close("unused spare expired")
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
            } catch (e: Exception) {
                log("[stations] spare session failed: ${e.message}")
            }
        }
    }

    /**
     * The phone switched networks: new requests get new sessions (over the new network), while the current ones
     * are left to finish what they're doing (a stream being handed over) and closed after `graceMs`. The known
     * path stays until a new session replaces it.
     */
    fun retire(reason: String, graceMs: Long = 20_000) {
        val old = control.values.toList()
        control.clear()
        for (s in spares.values) s.session.close(reason)
        spares.clear()
        lastFailure.clear()
        if (old.isNotEmpty()) scope.launch {
            kotlinx.coroutines.delay(graceMs)
            for (s in old) s.close(reason)
        }
    }

    /** Close every session but stay usable (the next call reconnects): the app went to the background. */
    fun closeSessions(reason: String) {
        for (s in control.values) s.close(reason)
        control.clear()
        for (s in spares.values) s.session.close(reason)
        spares.clear()
        lastFailure.clear()
        paths.clear()
    }

    fun closeAll() {
        for (s in control.values) s.close("backend closed")
        control.clear()
        for (s in spares.values) s.session.close("backend closed")
        spares.clear()
        scope.cancel()
    }

    companion object {
        const val SPARE_TTL_MS = 180_000L
        const val FAILURE_REUSE_MS = 2_000L
    }
}
