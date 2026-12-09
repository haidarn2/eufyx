package dev.eufyfix.core.direct

import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import java.util.concurrent.ConcurrentHashMap

/**
 * P2P sessions per station: one long-lived control session (commands, database, 24/7, downloads) and short-lived
 * media sessions (one per live stream, like the SDK's `#live:<channel>` sessions for a T8030), plus the cloud cipher
 * keys the level-2 negotiation needs (cached: one `get_ciphers` call per cipher id). Our sessions to a station take
 * turns at the LAN lookup ([LanTurnstile]), and the spare waits for the live views still connecting.
 */
internal class Stations(
    private val cloud: EufyCloud,
    private val log: (String) -> Unit,
    /** Where the cipher keys are kept between runs (encrypted by whoever supplies it); null = memory only. */
    private val cipherStore: CipherStore? = null,
) {
    /** Keeps the cloud's cipher keys between runs, so the first connect after a start doesn't wait on the cloud (~0.3 s). */
    interface CipherStore {
        fun load(): Map<Int, CipherKeys>
        fun save(all: Map<Int, CipherKeys>)
    }

    private val control = ConcurrentHashMap<String, P2PSession>()
    private val openLocks = ConcurrentHashMap<String, Mutex>()
    /** stationSn → the last failed control connect, reused for [FAILURE_REUSE_MS] instead of retrying at once. */
    private val lastFailure = ConcurrentHashMap<String, Pair<Long, Exception>>()
    private val cipherCache = ConcurrentHashMap<Int, CipherKeys>().also { m ->
        runCatching { cipherStore?.load()?.let { m.putAll(it) } }
    }
    /** stationSn -> how its latest connected session reached it ("LAN" | "direct" | "relay"). */
    private val paths = ConcurrentHashMap<String, String>()

    fun path(stationSn: String): String? = paths[stationSn]

    /** Every open session (control, spare, media), for the stats panel. */
    private val open = ConcurrentHashMap.newKeySet<P2PSession>()

    fun sessionsOf(stationSn: String): List<P2PSession> = open.filter { it.stationSn == stationSn && it.isConnected }

    /** Bumped by [retire]: sessions begun before it are on the old network. */
    @Volatile private var generation = 0
    /** Spares still connecting (closed by [retire]: they'd finish over the old network). */
    private val pendingSpares = ConcurrentHashMap.newKeySet<P2PSession>()

    private fun noteConnected(sn: String, s: P2PSession, gen: Int) {
        if (gen != generation) return // began on the network the phone has since left: not how it's reached now
        s.path?.let { paths[sn] = it }
        s.closeListeners += { if (control[sn]?.isConnected != true && spares[sn]?.session?.isConnected != true) paths.remove(sn) }
    }
    private val cipherLock = Mutex()

    /** `cloud`: how to reach the station from outside the LAN (null = LAN only). */
    class StationAddr(val sn: String, val p2pDid: String, val lanIp: String?, val adminUserId: String, val cloud: CloudLookup? = null)

    /** `fresh`: the key held didn't open the station's envelope (a kept one gone stale): drop it and ask the cloud. */
    private suspend fun cipherKeys(cipherId: Int, adminUserId: String, stationSn: String, fresh: Boolean = false): CipherKeys? {
        if (!fresh) cipherCache[cipherId]?.let { return it }
        return cipherLock.withLockCompat {
            if (fresh) cipherCache.remove(cipherId)
            cipherCache[cipherId] ?: run {
                val list = cloud.ciphers(listOf(cipherId), adminUserId, stationSn)
                var c = list.firstOrNull { it["cipher_id"].int == cipherId }
                if (c?.get("ecc_private_key") == null && list.firstOrNull()?.get("ecc_private_key") != null) c = list.first()
                val keys = c?.let { CipherKeys(it["ecc_private_key"].str, it["private_key"].str) }
                if (keys != null && (keys.ecc != null || keys.rsa != null)) {
                    cipherCache[cipherId] = keys
                    runCatching { cipherStore?.save(HashMap(cipherCache)) }
                }
                keys
            }
        }
    }

    /** The param table each station pushes on every session (1103 on channel 255), kept per station. */
    val tables = StationTables()

    /** Each station's LAN lookup turnstile, shared by every session to it. */
    private val turnstiles = ConcurrentHashMap<String, LanTurnstile>()

    /** `kind`: its place in the station's LAN lookup line (live views first, then control, then the spare). */
    fun newSession(addr: StationAddr, label: String, kind: LanTurnstile.Kind = LanTurnstile.Kind.CONTROL): P2PSession = newSessionRaw(addr, label, kind).also { s ->
        open += s
        s.frameListeners += tables.listener(addr.sn)
        genOf[s] = generation
        s.closeListeners += { open.remove(s); genOf.remove(s) }
    }

    private val genOf = ConcurrentHashMap<P2PSession, Int>()

    /**
     * The newest session to the station begun since the last network switch, spares aside (they start after the
     * session that matters has connected): how far it got.
     */
    fun connectStage(stationSn: String): Pair<String, String?>? {
        val g = generation
        val spareSet = spares.values.map { it.session }.toSet()
        val s = open.filter { it.stationSn == stationSn && genOf[it] == g && it !in pendingSpares && it !in spareSet && !it.isClosed }
            .maxByOrNull { it.createdAtMs } ?: return null
        return s.stage to s.path
    }

    private fun newSessionRaw(addr: StationAddr, label: String, kind: LanTurnstile.Kind): P2PSession = P2PSession(
        stationSn = addr.sn,
        p2pDid = addr.p2pDid,
        localAddress = addr.lanIp,
        adminUserId = addr.adminUserId,
        resolveCipher = { id, fresh -> cipherKeys(id, addr.adminUserId, addr.sn, fresh) },
        log = log,
        label = label,
        cloud = addr.cloud,
        lanTurn = turnstiles.computeIfAbsent(addr.sn) { LanTurnstile() }.join(kind),
    )

    /** A connect that failed because the phone switched networks under it (retried once over the new one). */
    private class StaleNetwork(cause: Throwable) : Exception(cause.message, cause)

    /** Control sessions still connecting: closed when the network changes (they're pinned to the old one). */
    private val connecting = ConcurrentHashMap.newKeySet<P2PSession>()

    /** The station's control session, connected and (when the station offers one) holding its level-2 key. */
    /** The station's control session if it is open and answering, else null. */
    fun openControlSession(stationSn: String): P2PSession? = control[stationSn]?.takeIf { it.isConnected && it.pathAnswering }

    suspend fun controlSession(addr: StationAddr): P2PSession =
        try { openControl(addr) } catch (e: StaleNetwork) { openControl(addr) }

    private suspend fun openControl(addr: StationAddr): P2PSession {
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
            val gen = generation
            val s = newSession(addr, "${addr.sn.takeLast(4)}/ctl", LanTurnstile.Kind.CONTROL).start()
            connecting += s
            try {
                s.awaitConnected()
                s.awaitLevel2(10_000)
            } catch (e: Exception) {
                s.close(if (e is kotlinx.coroutines.CancellationException) "cancelled while connecting (caller went away)" else "control connect failed: ${e.message}")
                if (e is kotlinx.coroutines.CancellationException) throw e
                // Begun on a network that has since gone: not this station's fault; try again over the new one
                // (and don't hand the stale error to everyone waiting behind it).
                if (gen != generation) throw StaleNetwork(e)
                lastFailure[addr.sn] = System.currentTimeMillis() to e
                throw e
            } finally {
                connecting -= s
            }
            if (gen != generation) {
                // The phone switched networks while this connected: serve this caller, but don't keep it as the
                // station's control session (the next caller gets one over the new network).
                scope.launch { kotlinx.coroutines.delay(RETIRE_GRACE_MS); s.close("the phone switched networks") }
                return@withLockCompat s
            }
            lastFailure.remove(addr.sn)
            noteConnected(addr.sn, s, gen)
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

    /** Media sessions still connecting, per station (not spares): a spare waits for them. */
    private val mediaConnecting = MutableStateFlow<Map<String, Int>>(emptyMap())

    private suspend fun openMedia(addr: StationAddr, label: String, spare: Boolean = false): P2PSession {
        val gen = generation
        if (!spare) mediaConnecting.update { it + (addr.sn to (it[addr.sn] ?: 0) + 1) }
        try {
            return connectMedia(addr, label, spare, gen)
        } finally {
            if (!spare) mediaConnecting.update { m -> (m[addr.sn] ?: 0).let { if (it <= 1) m - addr.sn else m + (addr.sn to it - 1) } }
        }
    }

    private suspend fun connectMedia(addr: StationAddr, label: String, spare: Boolean, gen: Int): P2PSession {
        val s = newSession(addr, label, if (spare) LanTurnstile.Kind.SPARE else LanTurnstile.Kind.MEDIA).start()
        if (spare) pendingSpares += s
        try {
            s.awaitConnected()
            if (!s.awaitLevel2(10_000)) throw StationKeyUnavailableException("no level-2 key from ${addr.sn.takeLast(4)}")
            noteConnected(addr.sn, s, gen)
        } catch (e: Exception) {
            s.close(if (e is kotlinx.coroutines.CancellationException) "cancelled while connecting (caller went away)" else "media connect failed: ${e.message}")
            throw e
        } finally {
            if (spare) pendingSpares -= s
        }
        if (spare && gen != generation) {
            s.close("the phone switched networks while it connected")
            throw kotlinx.coroutines.CancellationException("stale spare")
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

    /**
     * Open a spare media session for the station in the background (no-op when one is ready), once the live views to
     * it have connected: a spare looking up meanwhile would hold the LAN lookup turn, and the station's quiet time
     * after answering it, while a live view waits.
     */
    private val spareStarting = ConcurrentHashMap.newKeySet<String>()

    fun prepareSpare(addr: StationAddr) {
        if (spares.containsKey(addr.sn)) return
        // One at a time per station (a start and a handover right after it would otherwise open two).
        if (!spareStarting.add(addr.sn)) return
        scope.launch {
            try {
                mediaConnecting.first { addr.sn !in it }
                val s = openMedia(addr, "${addr.sn.takeLast(4)}/spare", spare = true)
                val prev = spares.putIfAbsent(addr.sn, Spare(s, System.currentTimeMillis()))
                spareStarting.remove(addr.sn)
                if (prev != null) s.close("a spare already exists")
                else {
                    kotlinx.coroutines.delay(SPARE_TTL_MS)
                    val cur = spares[addr.sn]
                    if (cur != null && cur.session === s && spares.remove(addr.sn, cur)) s.close("unused spare expired")
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
            } catch (e: Exception) {
                log("[stations] spare session failed: ${e.message}")
            } finally {
                spareStarting.remove(addr.sn)
            }
        }
    }

    /**
     * The phone switched networks: new requests get new sessions (over the new network), while the current ones
     * are left to finish what they're doing (a stream being handed over) and closed after `graceMs`. The known
     * path stays until a new session replaces it.
     */
    fun retire(reason: String, graceMs: Long = RETIRE_GRACE_MS) {
        generation++
        for (s in connecting.toList()) s.close(reason)
        val old = control.values.toList()
        control.clear()
        for (s in spares.values) s.session.close(reason)
        spares.clear()
        for (s in pendingSpares.toList()) s.close(reason)
        lastFailure.clear()
        if (old.isNotEmpty()) scope.launch {
            kotlinx.coroutines.delay(graceMs)
            for (s in old) s.close(reason)
        }
    }

    /** Close every session but stay usable (the next call reconnects): the app went to the background. */
    fun closeSessions(reason: String) {
        generation++
        for (s in connecting.toList()) s.close(reason)
        for (s in pendingSpares.toList()) s.close(reason)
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
        // Media sessions too (a live stream's own close is scheduled on a scope that's going away).
        for (s in open.toList()) s.close("backend closed")
        scope.cancel()
    }

    companion object {
        const val SPARE_TTL_MS = 180_000L
        const val FAILURE_REUSE_MS = 2_000L
        const val RETIRE_GRACE_MS = 20_000L
    }
}
