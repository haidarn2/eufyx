package dev.eufyfix.core.direct

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonElement
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.SocketTimeoutException
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean

/** One reassembled P2P frame. `data` is decrypted (level 1/2) for commands; media frames are left as received. */
internal class P2PFrame(
    val commandId: Int,
    val channel: Int,
    val signCode: Int,
    val version: Int,
    val dataType: Int,
    /** Decrypted body (= [raw] for media and clear frames). */
    val data: ByteArray,
    /** The frame body as received. */
    val raw: ByteArray,
    /** Parsed JSON when the body is a JSON text (non-media frames only). */
    val json: JsonElement?,
)

internal class CipherKeys(val ecc: String?, val rsa: String?)

internal class P2PUnreachableException(message: String) : Exception(message)

/**
 * Pins each new P2P socket to the network that's current when it's made (set by the app: Android's
 * `Network.bindSocket`). A pinned session keeps using its network after the phone switches (as long as that network
 * is up), so a stream can keep playing while its replacement connects over the new one.
 */
object NetworkBinder {
    @Volatile var bind: ((DatagramSocket) -> Unit)? = null
    /** Whether the phone is on mobile data (a carrier's 10.x address is no LAN to look for the HomeBase on). */
    @Volatile var cellular: () -> Boolean = { false }

    internal fun pin(s: DatagramSocket) {
        try { bind?.invoke(s) } catch (_: Exception) {}
    }
}

/** How to reach a station from anywhere: its DSK key and eufy's lookup servers for it (from `app_conn`). */
internal class CloudLookup(val dskKey: String, val servers: List<InetSocketAddress>)
internal class StationKeyUnavailableException(message: String) : Exception(message)

/**
 * A P2P (UDP) session to one station: lookup, CHECK_CAM handshake, per-datagram ACKs, in-order delivery
 * with a short reorder window, frame reassembly, level-1 (AES-128-ECB) and level-2 (AES-256-GCM, key from
 * CMD_GATEWAYINFO via the cloud cipher) crypto, retransmission of our commands until acknowledged, heartbeat and
 * a clean END. A port of the SDK's `P2PSession` (index.js 17255–19480).
 *
 * Finding the station: on the LAN by broadcast / its LAN address (answers in ~0.3 s); and, with [cloud], from
 * anywhere: eufy's lookup servers (LOOKUP_WITH_KEY) answer with the station's public address and both sides punch
 * through their NATs with CHECK_CAM; if that hasn't connected a while after the servers accepted the request, the
 * vendor's relay handshake (ListReq_DSK, RLY_HELLO, RLY_PORT, RLY_REQ, then RLY_TO/RLY_PKT and RLY_RDY) routes the
 * session through a eufy relay. The cloud path starts a moment after the LAN one, so at home the LAN wins.
 *
 * Our sessions to one station take turns at the LAN lookup ([lanTurn], [LanTurnstile]): the HomeBase gives lookups
 * that arrive together the same session port, which only one session can have.
 *
 * Threading: one "pump" thread per session receives datagrams, runs timers between reads and calls the frame
 * listeners in order. Listeners must be quick. Sending is safe from any thread.
 */
internal class P2PSession(
    val stationSn: String,
    private val p2pDid: String,
    private val localAddress: String?,
    val adminUserId: String,
    /** The cloud's keys for a cipher id; `fresh` = the ones held didn't open the station's envelope, ask again. */
    private val resolveCipher: (suspend (cipherId: Int, fresh: Boolean) -> CipherKeys?)?,
    internal val log: (String) -> Unit = {},
    val label: String = stationSn.takeLast(4),
    private val broadcast: Boolean = true,
    private val cloud: CloudLookup? = null,
    /** This session's place in the station's LAN lookup line (null: it looks whenever it likes). */
    private val lanTurn: LanTurnstile.Turn? = null,
) : AutoCloseable {
    private val level1Key = P2PWire.level1Key(stationSn, p2pDid)
    private val socket = DatagramSocket(null as java.net.SocketAddress?).apply {
        try {
            reuseAddress = false
            try { receiveBufferSize = 4 * 1024 * 1024 } catch (_: Exception) {}
            bind(InetSocketAddress(0))
            NetworkBinder.pin(this)
            try { this.broadcast = true } catch (_: Exception) {}
            soTimeout = 20
        } catch (e: Exception) {
            close() // the session never gets made, so nothing else would
            throw e
        }
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val closed = AtomicBoolean(false)
    private val connectedSignal = CompletableDeferred<Unit>()
    private val level2Signal = CompletableDeferred<Boolean>()

    /** Why the session ended (for logs and errors). */
    @Volatile var closeReason: String? = null
        private set

    @Volatile var peer: InetSocketAddress? = null
        private set
    val isConnected get() = peer != null && !closed.get()
    val isClosed get() = closed.get()

    @Volatile private var level2Key: ByteArray? = null
    val hasLevel2Key get() = level2Key != null
    /** The RSA form's AES-128-ECB key (gateway info version ≠ 8): seals 1350 envelopes only (SDK `level2EcbKey`). */
    @Volatile private var level2EcbKey: ByteArray? = null
    val hasLevel2EcbKey get() = level2EcbKey != null
    /** The station answered CMD_GATEWAYINFO with a refusal (-103): it takes some commands in the clear (SDK `gatewayRefused`). */
    @Volatile var gatewayRefused = false
        private set
    @Volatile var gatewayCipherId: Int? = null
        private set
    @Volatile private var level2Negotiating = false
    @Volatile private var lastPeerAnswerNs = 0L
    @Volatile var connectedAtMs = 0L
        private set
    private var lastPongData: ByteArray? = null

    private val sendLock = Any()
    private var seq = 0
    private var level2Seq = 0

    /** Our DATA datagrams not yet ACKed: seq → (datagram, firstSent, lastSent). */
    private class Unacked(val datagram: ByteArray, val first: Long, var last: Long)
    private val unacked = HashMap<Int, Unacked>()

    val frameListeners = CopyOnWriteArrayList<(P2PFrame) -> Unit>()
    /** Raised when a hole in the inbound video sequence was skipped (media consumers resync on a keyframe). */
    val videoGapListeners = CopyOnWriteArrayList<() -> Unit>()
    val closeListeners = CopyOnWriteArrayList<() -> Unit>()

    private val createdAt = System.currentTimeMillis()
    val createdAtMs get() = createdAt
    private val pump = Thread({ runPump() }, "p2p-$label").apply { isDaemon = true; priority = Thread.MAX_PRIORITY - 1 }

    // ---- inbound sequencing / reassembly state (pump thread only) ----
    private val lastSeq = IntArray(4) { -1 }
    private class Held(val body: ByteArray)
    private val reorder = Array(4) { HashMap<Int, Held>() }
    private val reorderDeadline = LongArray(4)
    /** Video reorder measurements (holes, how long a resend took to fill one, why one was given up), logged every 30 s. */
    private var rsSince = 0L; private var rsHoles = 0; private var rsFilled = 0; private var rsWaitMax = 0L; private var rsWaitSum = 0L
    private var rsHeldMax = 0; private var rsByCap = 0; private var rsByDeadline = 0; private var rsNextLog = 0L
    private class Pending(val header: P2PWire.FrameHeader?, var buf: ByteArray, var filled: Int)
    private val pending = arrayOfNulls<Pending>(4)

    fun start(): P2PSession {
        pump.start()
        return this
    }

    /** Wait for the handshake; throws [P2PUnreachableException] after `timeoutMs`. */
    suspend fun awaitConnected(timeoutMs: Long = if (cloud != null) 40_000 else 20_000) {
        withTimeoutOrNull(timeoutMs) { connectedSignal.await() }
            ?: throw P2PUnreachableException("HomeBase ${stationSn.takeLast(4)} could not be reached in ${timeoutMs / 1000} s (${lookupProgress()})")
        if (closed.get()) throw P2PUnreachableException("session to ${stationSn.takeLast(4)} closed before connecting: $closeReason")
    }

    /** Wait for the level-2 key; false when the station offers none (or it did not arrive in time). */
    suspend fun awaitLevel2(timeoutMs: Long = 10_000): Boolean {
        if (level2Key != null) return true
        return withTimeoutOrNull(timeoutMs) { level2Signal.await() } ?: false
    }

    /** False when the station stopped answering our heartbeat for 15 s. */
    val pathAnswering: Boolean
        get() = lastPeerAnswerNs == 0L || System.nanoTime() - lastPeerAnswerNs < 15_000_000_000L

    // ---------------------------------------------------------------------------------------------
    // Pump

    private var nextLookupNs = 0L
    /** When this session first had its LAN lookup turn (the fast lookup cadence counts from then). */
    private var lanSinceNs: Long? = null
    private var nextPingNs = 0L
    private var nextTimersNs = 0L
    private var connectDeadlineNs = 0L

    private fun runPump() {
        val buf = ByteArray(65536)
        val pkt = DatagramPacket(buf, buf.size)
        connectDeadlineNs = System.nanoTime() + 45_000_000_000L
        // No LAN to try (e.g. on mobile data): no reason to give it a head start.
        cloudStartNs = System.nanoTime() + if (!NetworkBinder.cellular() && hasLanAddress()) CLOUD_DELAY_NS else 0L
        var soTimeoutMs = 20
        // The first lookup now, not after the first receive timeout.
        try { nextTimersNs = System.nanoTime() + 10_000_000L; timers(System.nanoTime()) } catch (_: Exception) {}
        try {
            while (!closed.get()) {
                // Connected and nothing to retransmit or reorder: the next timer is the 5 s ping, so wake 5x a
                // second instead of 50 (a stream's datagrams wake us anyway).
                val idle = peer != null && reorder.all { it.isEmpty() } && synchronized(sendLock) { unacked.isEmpty() }
                val want = if (idle) 200 else 20
                if (want != soTimeoutMs) { soTimeoutMs = want; try { socket.soTimeout = want } catch (_: Exception) {} }
                var got = false
                try {
                    pkt.setData(buf, 0, buf.size)
                    socket.receive(pkt)
                    got = true
                } catch (_: SocketTimeoutException) {
                }
                if (got) {
                    try {
                        onDatagram(buf, pkt.length, pkt.address, pkt.port)
                    } catch (e: Exception) {
                        log("[p2p $label] datagram handling failed: $e")
                    }
                }
                val now = System.nanoTime()
                if (now >= nextTimersNs) {
                    nextTimersNs = now + 10_000_000L
                    timers(now)
                }
            }
        } catch (e: Exception) {
            if (!closed.get()) log("[p2p $label] receive loop failed: $e")
            stopReason = "receive loop failed: $e"
        } catch (e: Throwable) {
            stopReason = "receive loop crashed: $e"
            throw e
        } finally {
            if (!closed.get()) close(stopReason ?: "receive loop ended")
        }
    }

    private fun timers(now: Long) {
        val p = peer
        if (p == null) {
            // Asked on every tick, so a session that stops looking gives up its turn at once.
            if (lanTurn?.mayLook(now) != false) {
                val since = lanSinceNs ?: now.also { lanSinceNs = it }
                if (now >= nextLookupNs) {
                    // Fast at first (a LAN answer takes ~0.3 s), then the SDK's 1 s cadence.
                    nextLookupNs = now + if (now - since < 2_000_000_000L) 100_000_000L else 1_000_000_000L
                    sendLanLookups()
                }
            }
            // The remote path never waits for a turn.
            sendCloudLookups(now)
            if (now > connectDeadlineNs) close("not reachable within 45 s (${lookupProgress()})")
            return
        }
        // The LAN shortcut wasn't taken up (nothing of ours acknowledged): do the standard handshake instead.
        if (fastPending && now - fastAtNs > FAST_CONFIRM_NS) {
            fastPending = false
            log("[p2p $label] the quick LAN handshake got no answer: falling back to CHECK_CAM")
            peer = null
            path = null
            nextLookupNs = now + 100_000_000L
            beginCheckCam(p)
            return
        }
        if (now >= nextPingNs) {
            nextPingNs = now + 5_000_000_000L
            pingSentNs = now
            sendTo(p, P2PWire.frameMessage(P2PWire.PING, lastPongData))
        }
        // Retransmit our unacknowledged commands every 150 ms, for up to 3 s. (Right after the LAN shortcut the
        // station takes 60–120 ms to start listening and misses what came before: sooner then, until it answers.)
        val ms = System.currentTimeMillis()
        val resendMs = if (fastPending) 30 else 150
        val resend = ArrayList<ByteArray>()
        synchronized(sendLock) {
            val it = unacked.entries.iterator()
            while (it.hasNext()) {
                val (_, u) = it.next()
                if (ms - u.first > 3_000) { it.remove(); continue }
                if (ms - u.last >= resendMs) { u.last = ms; resend += u.datagram }
            }
        }
        for (d in resend) sendTo(p, d)
        for (dt in 0 until 4) if (reorder[dt].isNotEmpty() && now >= reorderDeadline[dt]) { if (dt == P2PWire.DT_VIDEO) rsByDeadline++; abandonHole(dt) }
        if (rsHoles > 0 && now >= rsNextLog) {
            if (rsNextLog != 0L) {
                log("[p2p $label] video reorder (cap $REORDER_CAP): $rsHoles holes, $rsFilled filled (avg ${if (rsFilled > 0) rsWaitSum / rsFilled else 0} ms, max $rsWaitMax ms), most held $rsHeldMax, given up $rsByCap at the cap, $rsByDeadline at the deadline")
                rsHoles = 0; rsFilled = 0; rsWaitMax = 0; rsWaitSum = 0; rsHeldMax = 0; rsByCap = 0; rsByDeadline = 0
            }
            rsNextLog = now + 30_000_000_000L
        }
    }

    private fun sendLanLookups() {
        val payload = byteArrayOf(0, 0)
        val msg = P2PWire.frameMessage(P2PWire.LOCAL_LOOKUP, payload)
        if (broadcast) {
            sendTo(InetSocketAddress("255.255.255.255", P2PWire.LOCAL_LOOKUP_PORT), msg)
            // Each interface's own broadcast address too: the limited broadcast doesn't leave every host (a
            // multi-homed PC), and the address the cloud has for the station can be stale.
            for (a in subnetBroadcasts) sendTo(InetSocketAddress(a, P2PWire.LOCAL_LOOKUP_PORT), msg)
        }
        localAddress?.let {
            sendTo(InetSocketAddress(it, P2PWire.LOCAL_LOOKUP_PORT), msg)
        }
    }

    private val subnetBroadcasts: List<InetAddress> by lazy {
        if (NetworkBinder.cellular()) emptyList() else try {
            java.net.NetworkInterface.getNetworkInterfaces()?.toList().orEmpty()
                .filter { it.isUp && !it.isLoopback }
                .flatMap { ni -> ni.interfaceAddresses.mapNotNull { ia -> ia.broadcast?.takeIf { ia.address is java.net.Inet4Address && ia.address.isSiteLocalAddress } } }
                .distinct().take(4)
        } catch (_: Exception) { emptyList() }
    }

    // ---- the LAN shortcut (pump thread only) ----
    // A station answers CHECK_CAM with ~270 ms of NAT punching (51 packets, 5 ms apart) before its CAM_ID. On a LAN
    // there's nothing to punch: answering its lookup reply with P2P_RDY opens the session at once (measured on a
    // HomeBase 3: the first command is answered ~250 ms sooner). The station sends no CAM_ID then, so the session
    // counts as connected right away and is confirmed by the first ACK or DATA; without one, CHECK_CAM as before.
    private var fastTried = false
    private var fastPending = false
    private var fastAtNs = 0L

    private fun beginFast(addr: InetSocketAddress) {
        fastTried = true
        fastPending = true
        fastAtNs = System.nanoTime()
        sendTo(addr, P2PWire.frameMessage(P2PWire.P2P_RDY, P2PWire.checkCamPayload(p2pDid)))
        onConnected(addr)
    }

    // ---- remote: cloud lookup, NAT punching, relay (pump thread only) ----

    private var cloudStartNs = 0L
    private var nextCloudNs = 0L
    /** When the lookup servers accepted our request (P2P_REQ_ACK result 0); 0 = not yet. */
    @Volatile private var acceptedAtNs = 0L
    private var selfHost: String? = null
    private var selfHostTried = false
    @Volatile private var sawLookupAddr = false
    private class Relay {
        var step = "list" // list, hello, port, request
        var stepAt = System.nanoTime()
        val relays = ArrayList<InetSocketAddress>()
        var via: InetSocketAddress? = null
        var mark = 0L
    }
    @Volatile private var relay: Relay? = null
    /** Relays that didn't get us through (a handshake stuck at RLY_REQ): skipped when starting over. */
    private val badRelays = HashSet<InetSocketAddress>()
    private val didBuf by lazy { P2PWire.p2pDidToBuffer(p2pDid) }
    /** How this session reached the station: "LAN", "direct" (punched) or "relay". */
    @Volatile var path: String? = null
        private set

    /** How far the connect got, for the UI (see dev.eufyfix.core.api.ConnectStage). */
    val stage: String
        get() = when {
            closed.get() -> "closed"
            peer != null -> if (level2Key == null) "securing" else "connected"
            relay != null -> "relay"
            sawLookupAddr -> "punching"
            else -> "looking"
        }

    /** Where the connect got to, for errors. */
    private fun lookupProgress(): String = buildString {
        append("LAN: ").append(localAddress ?: "broadcast only")
        if (cloud == null) append("; no cloud lookup (no DSK key or lookup servers)")
        else {
            append("; cloud: ")
            append(
                when {
                    acceptedAtNs == 0L -> "the lookup servers didn't accept the request"
                    sawLookupAddr -> "got the HomeBase's address, the NAT punch didn't connect"
                    else -> "accepted, no address yet"
                },
            )
            append("; relay: ").append(relay?.step ?: "not started")
        }
    }

    /** Whether this device has a private IPv4 address on some interface (Wi-Fi / Ethernet), i.e. a LAN to look on. */
    private fun hasLanAddress(): Boolean = try {
        java.net.NetworkInterface.getNetworkInterfaces()?.toList().orEmpty().any { ni ->
            ni.isUp && !ni.isLoopback && ni.inetAddresses.toList().any { it is java.net.Inet4Address && it.isSiteLocalAddress }
        }
    } catch (_: Exception) { true }

    /** Our own outbound address (the one the OS would route to the internet); no packet is sent. */
    private fun detectSelfHost(): String? = try {
        DatagramSocket().use { s ->
            NetworkBinder.pin(s)
            s.connect(InetSocketAddress("8.8.8.8", 53))
            s.localAddress?.hostAddress?.takeIf { it != "0.0.0.0" && !it.contains(':') }
        }
    } catch (_: Exception) { null }

    private fun sendCloudLookups(now: Long) {
        val c = cloud ?: return
        if (peer != null || now < cloudStartNs || now < nextCloudNs) return
        nextCloudNs = now + 1_000_000_000L
        if (!selfHostTried) { selfHostTried = true; selfHost = detectSelfHost() }
        val self = selfHost
        val msg = if (self != null) P2PWire.frameMessage(P2PWire.LOOKUP_WITH_KEY, P2PWire.lookupWithKeyPayload(p2pDid, self, socket.localPort, c.dskKey))
            else P2PWire.frameMessage(P2PWire.LOOKUP_WITH_KEY2, P2PWire.lookupWithKey2Payload(p2pDid, c.dskKey))
        for (srv in c.servers) sendTo(srv, msg)
        // No direct path a while after the servers accepted the request: also try a relay (the punch keeps going;
        // whichever connects first wins).
        if (relay == null && acceptedAtNs != 0L && now - acceptedAtNs > (if (NetworkBinder.cellular()) RELAY_AFTER_CELL_NS else RELAY_AFTER_NS)) {
            relay = Relay()
            log("[p2p $label] no direct path yet: trying a eufy relay")
        }
        // A relay handshake that's stuck (seen at the last step: no RLY_TO/RLY_RDY ever came): start over, with
        // another relay.
        relay?.let { r ->
            if (r.step != "list" && now - r.stepAt > RELAY_STEP_TIMEOUT_NS) {
                r.via?.let { badRelays += InetSocketAddress(it.address, 0) }
                log("[p2p $label] relay stuck at ${r.step}: starting over")
                relay = Relay()
            }
        }
        sendRelay()
    }

    private fun sendRelay() {
        val r = relay ?: return
        val c = cloud ?: return
        if (peer != null) return
        when (r.step) {
            "list" -> {
                val m = P2PWire.frameMessage(P2PWire.LOOKUP_WITH_KEY2, P2PWire.lookupWithKey2Payload(p2pDid, c.dskKey))
                for (srv in c.servers) sendTo(srv, m)
            }
            "hello" -> {
                val m = P2PWire.frameMessage(P2PWire.RLY_HELLO)
                for (a in r.relays) sendTo(a, m)
            }
            "port" -> r.via?.let { sendTo(it, P2PWire.frameMessage(P2PWire.RLY_PORT)) }
            "request" -> r.via?.let { v ->
                val m = P2PWire.frameMessage(P2PWire.RLY_REQ, P2PWire.relayRequestPayload(p2pDid, v.address.hostAddress ?: return, v.port, r.mark))
                for (srv in c.servers) sendTo(srv, m)
            }
        }
    }

    private fun onRelayMessage(type: Int, b: ByteArray, len: Int, from: InetAddress, port: Int) {
        val r = relay ?: return
        if (peer != null) return
        when (type) {
            P2PWire.R_LIST_REQ_ACK -> {
                if (r.step != "list" && r.step != "hello") return
                for ((h, pt) in P2PWire.parseRelayList(b, len)) {
                    val a = InetSocketAddress(h, pt)
                    if (r.relays.none { it == a } && badRelays.none { it.address == a.address }) r.relays += a
                }
                if (r.relays.isNotEmpty()) r.step = "hello"
            }
            P2PWire.R_RLY_HELLO_ACK -> {
                if (r.step != "hello" || r.relays.none { it.address == from && it.port == port }) return
                r.via = InetSocketAddress(from, port)
                r.step = "port"
            }
            P2PWire.R_RLY_PORT_ACK -> {
                val v = r.via
                if (r.step != "port" || v == null || len < 10) return
                r.mark = b.u32be(4)
                r.via = InetSocketAddress(v.address, b.u16be(8))
                r.step = "request"
            }
            else -> return
        }
        r.stepAt = System.nanoTime()
        log("[p2p $label] relay: ${r.step}")
        sendRelay()
    }

    private val sendFailures = java.util.Collections.synchronizedSet(HashSet<String>())

    /**
     * Sends from other threads (the app's, possibly Android's main thread, where socket I/O is forbidden) go through
     * one sender thread, in order; the pump thread (ACKs, heartbeat, retransmits) sends directly.
     */
    private val sender = java.util.concurrent.Executors.newSingleThreadExecutor { r -> Thread(r, "p2p-send-$label").apply { isDaemon = true } }

    private fun sendTo(addr: InetSocketAddress, bytes: ByteArray) {
        if (closed.get()) return
        if (Thread.currentThread() === pump) sendNow(addr, bytes)
        else try { sender.execute { sendNow(addr, bytes) } } catch (_: java.util.concurrent.RejectedExecutionException) {}
    }

    private fun sendNow(addr: InetSocketAddress, bytes: ByteArray) {
        if (closed.get()) return
        try {
            socket.send(DatagramPacket(bytes, bytes.size, addr))
        } catch (e: Exception) {
            if (!closed.get() && sendFailures.add("$addr ${e.javaClass.simpleName}")) log("[p2p $label] send to $addr failed: $e")
            // Android 17+ blocks LAN traffic (EPERM) until the app holds ACCESS_LOCAL_NETWORK. Waiting out the
            // lookup timeout would just spin; fail now so the caller can say why.
            // (With a cloud lookup there's still the remote path: keep going.)
            if (peer == null && cloud == null && !addr.address.isBroadcast() && e.message?.contains("EPERM") == true) close(LOCAL_NETWORK_BLOCKED)
        }
    }

    // ---- stats (written on the pump thread) ----
    @Volatile var rxDatagrams = 0L
        private set
    @Volatile var rxBytes = 0L
        private set
    @Volatile var gapsSkipped = 0L
        private set
    /** Last heartbeat round trip (PING -> PONG), ms. */
    @Volatile var rttMs: Int? = null
        private set
    @Volatile private var pingSentNs = 0L

    private fun onDatagram(b: ByteArray, len: Int, from: InetAddress, port: Int) {
        if (len < 4 || b[0] != 0xF1.toByte()) return
        rxDatagrams++
        rxBytes += len
        val type = b.u8(1)
        val p = peer
        if (DEBUG_P2P && p == null) log("[p2p $label] <<< ${from.hostAddress}:$port type=${"%02x".format(type)} len=$len")
        val fromPeer = p != null && p.address == from && p.port == port
        if (fromPeer && (type == P2PWire.R_PONG || type == P2PWire.R_ACK)) lastPeerAnswerNs = System.nanoTime()
        if (fromPeer && fastPending && (type == P2PWire.R_ACK || type == P2PWire.R_DATA)) fastPending = false
        when (type) {
            P2PWire.R_LOCAL_LOOKUP_RESP -> if (p == null) {
                val addr = InetSocketAddress(from, port)
                // Only for this station's own answer (it carries its P2P id), from a LAN address, once.
                val own = len >= 24 && b.copyOfRange(4, 24).contentEquals(didBuf)
                if (own && lanTurn != null) {
                    // Another of our sessions has this port (lookups answered together get the same one): answering
                    // it would only lead to a 500 ms wait and CHECK_CAM to a dead port. Keep looking, at the fast cadence.
                    if (!lanTurn.claim(addr)) {
                        log("[p2p $label] lookup answer names a port another session has: looking again")
                        lanSinceNs = System.nanoTime()
                        return
                    }
                    lanTurn.done()
                }
                if (FAST_LAN && !fastTried && own && (from.isSiteLocalAddress || from.isLinkLocalAddress)) beginFast(addr)
                else beginCheckCam(addr)
            }
            P2PWire.R_CAM_ID -> if (p == null) onConnected(InetSocketAddress(from, port)) else if (fromPeer) fastPending = false
            P2PWire.R_PING -> sendTo(InetSocketAddress(from, port), P2PWire.frameMessage(P2PWire.PONG))
            P2PWire.R_PONG -> {
                lastPongData = if (len > 4) b.copyOfRange(4, len) else null
                val sent = pingSentNs
                if (fromPeer && sent != 0L) { rttMs = ((System.nanoTime() - sent) / 1_000_000).toInt(); pingSentNs = 0L }
            }
            P2PWire.R_ACK -> onAck(b, len)
            P2PWire.R_DATA -> if (fromPeer) onData(b, len)
            P2PWire.R_END -> if (fromPeer) close("the station ended the session (END)")
            // Remote: the station's public address from a lookup server; punch towards it.
            P2PWire.R_LOOKUP_ADDR -> if (p == null && len >= 12) {
                val (h, pt) = P2PWire.readAddress(b, 4)
                if (h != "0.0.0.0") {
                    if (!sawLookupAddr) log("[p2p $label] lookup server answered with the HomeBase's public address")
                    sawLookupAddr = true
                    beginCheckCam(InetSocketAddress(h, pt))
                }
            }
            P2PWire.R_P2P_REQ_ACK -> if (p == null && acceptedAtNs == 0L && len > 4 && b[4].toInt() == 0) acceptedAtNs = System.nanoTime()
            P2PWire.R_LIST_REQ_ACK, P2PWire.R_RLY_HELLO_ACK, P2PWire.R_RLY_PORT_ACK, P2PWire.R_RLY_REQ_ACK -> onRelayMessage(type, b, len, from, port)
            // A relay endpoint to register with: answer with RLY_PKTs carrying its handle.
            P2PWire.R_RLY_TO -> if (p == null && len >= 24) {
                val (h, pt) = P2PWire.readAddress(b, 4)
                if (h != "0.0.0.0") {
                    val m = P2PWire.frameMessage(P2PWire.RLY_PKT, P2PWire.relayPacketPayload(b.u32be(20), p2pDid))
                    val to = InetSocketAddress(h, pt)
                    repeat(4) { sendTo(to, m) }
                }
            }
            // The relay has a path to the station: the relay is our peer from here.
            P2PWire.R_RLY_RDY -> if (p == null && len >= 24 && b.copyOfRange(4, 24).contentEquals(didBuf)) {
                path = "relay"
                onConnected(InetSocketAddress(from, port))
            }
        }
    }

    private fun beginCheckCam(addr: InetSocketAddress) {
        val msg = P2PWire.frameMessage(P2PWire.CHECK_CAM, P2PWire.checkCamPayload(p2pDid))
        sendTo(addr, msg)
        for (port in addr.port - 3..addr.port + 3) if (port != addr.port && port in 1..65535) sendTo(InetSocketAddress(addr.address, port), msg)
    }

    private fun onConnected(addr: InetSocketAddress) {
        if (path == null) path = if (addr.address.isSiteLocalAddress || addr.address.isLinkLocalAddress) "LAN" else "direct"
        peer = addr
        lanTurn?.done()
        connectedAtMs = System.currentTimeMillis()
        lastPeerAnswerNs = System.nanoTime()
        log("[p2p $label] connected ($path) to ${if (path == "LAN") addr.address.hostAddress + ":" + addr.port else "a public address"} after ${System.currentTimeMillis() - createdAt} ms")
        sendCommand(Cmd.GATEWAYINFO)
        pingSentNs = System.nanoTime()
        sendTo(addr, P2PWire.frameMessage(P2PWire.PING, lastPongData))
        nextPingNs = System.nanoTime() + 5_000_000_000L
        if (resolveCipher == null) level2Signal.complete(false)
        connectedSignal.complete(Unit)
    }

    private fun onAck(b: ByteArray, len: Int) {
        if (len < 8 || b[4] != 0xD1.toByte()) return
        if (b.u8(5) != P2PWire.DT_DATA) return
        val count = b.u16be(6)
        synchronized(sendLock) {
            var i = 0
            while (i < count && 10 + 2 * i <= len) {
                unacked.remove(b.u16be(8 + 2 * i)); i++
            }
        }
    }

    // ---- inbound DATA: ack, order, reassemble ----

    private fun onData(b: ByteArray, len: Int) {
        if (len < 8) return
        val dataType = b.u8(5) and 3
        val s = b.u16be(6)
        peer?.let { sendTo(it, P2PWire.frameMessage(P2PWire.ACK, P2PWire.ackPayload(b.u8(5), s))) }
        val prev = lastSeq[dataType]
        // Nothing seen yet: the station counts from 0, so an early later piece leaves a hole for 0..s-1.
        val advance = if (prev < 0) (if (s < 64) s + 1 else 1) else (s - prev) and 0xffff
        if (advance == 0) return
        if (advance > 32768) {
            if (65536 - advance <= 1024) return // a stale retransmit
            // The station restarted its sequence.
            reorder[dataType].clear(); pending[dataType] = null
            if (dataType == P2PWire.DT_VIDEO) videoGap()
            lastSeq[dataType] = s
            reassemble(dataType, b, 8, len - 8)
            return
        }
        if (advance == 1) {
            lastSeq[dataType] = s
            reassemble(dataType, b, 8, len - 8)
            drainReorder(dataType)
            return
        }
        val held = reorder[dataType]
        if (!held.containsKey(s)) held[s] = Held(b.copyOfRange(8, len))
        if (dataType == P2PWire.DT_VIDEO) {
            if (rsSince == 0L) { rsSince = System.nanoTime(); rsHoles++ }
            rsHeldMax = maxOf(rsHeldMax, held.size)
        }
        if (held.size > REORDER_CAP) { if (dataType == P2PWire.DT_VIDEO) rsByCap++; abandonHole(dataType); return }
        if (held.size == 1) reorderDeadline[dataType] = System.nanoTime() + (if (dataType == P2PWire.DT_VIDEO) 700 else 250) * 1_000_000L
    }

    private fun drainReorder(dt: Int) {
        val held = reorder[dt]
        if (held.isEmpty()) return
        while (true) {
            val next = (lastSeq[dt] + 1) and 0xffff
            val h = held.remove(next) ?: break
            lastSeq[dt] = next
            reassemble(dt, h.body, 0, h.body.size)
        }
        if (held.isNotEmpty()) reorderDeadline[dt] = System.nanoTime() + (if (dt == P2PWire.DT_VIDEO) 700 else 250) * 1_000_000L
        else if (dt == P2PWire.DT_VIDEO && rsSince != 0L) {
            val w = (System.nanoTime() - rsSince) / 1_000_000L
            rsSince = 0L; rsFilled++; rsWaitSum += w; rsWaitMax = maxOf(rsWaitMax, w)
        }
    }

    private fun abandonHole(dt: Int) {
        val held = reorder[dt]
        if (held.isEmpty()) return
        gapsSkipped++
        pending[dt] = null
        if (dt == P2PWire.DT_VIDEO) videoGap()
        val last = lastSeq[dt]
        val earliest = held.keys.minByOrNull { (it - last) and 0xffff }!!
        lastSeq[dt] = (earliest - 1) and 0xffff
        val video = dt == P2PWire.DT_VIDEO
        if (video) rsSince = 0L
        drainReorder(dt)
        if (video && held.isNotEmpty()) rsSince = System.nanoTime()
    }

    private fun videoGap() {
        for (l in videoGapListeners) try { l() } catch (e: Exception) { log("[p2p $label] gap listener: $e") }
    }

    private fun reassemble(dt: Int, b: ByteArray, off0: Int, len0: Int) {
        var off = off0
        var len = len0
        val p = pending[dt]
        pending[dt] = null
        if (p != null && p.header == null) {
            // A frame header cut by the datagram boundary: join it with this datagram.
            val joined = ByteArray(p.filled + len)
            System.arraycopy(p.buf, 0, joined, 0, p.filled)
            System.arraycopy(b, off, joined, p.filled, len)
            reassembleFrom(dt, joined, 0, joined.size)
            return
        }
        if (p != null) {
            val need = p.header!!.bytesToRead - p.filled
            val take = minOf(need, len)
            System.arraycopy(b, off, p.buf, p.filled, take)
            p.filled += take
            off += take; len -= take
            if (p.filled < p.header.bytesToRead) { pending[dt] = p; return }
            handleFrame(p.header, p.buf, dt)
        }
        reassembleFrom(dt, b, off, len)
    }

    private fun reassembleFrom(dt: Int, b: ByteArray, off0: Int, len0: Int) {
        var off = off0
        var len = len0
        while (len >= P2PWire.FRAME_HEADER && P2PWire.isFrameStart(b, off, len)) {
            val h = P2PWire.parseFrameHeader(b, off)
            val avail = len - P2PWire.FRAME_HEADER
            if (h.bytesToRead < 0 || h.bytesToRead > 8 * 1024 * 1024) return
            if (avail < h.bytesToRead) {
                val buf = ByteArray(h.bytesToRead)
                System.arraycopy(b, off + P2PWire.FRAME_HEADER, buf, 0, avail)
                pending[dt] = Pending(h, buf, avail)
                return
            }
            handleFrame(h, b.copyOfRange(off + P2PWire.FRAME_HEADER, off + P2PWire.FRAME_HEADER + h.bytesToRead), dt)
            off += P2PWire.FRAME_HEADER + h.bytesToRead
            len -= P2PWire.FRAME_HEADER + h.bytesToRead
        }
        if (len in 1 until P2PWire.FRAME_HEADER && P2PWire.isMagicPrefix(b, off, len)) {
            pending[dt] = Pending(null, b.copyOfRange(off, off + len), len)
        }
    }

    // ---- frame handling ----

    private val dbChunks = java.io.ByteArrayOutputStream()
    @Volatile private var dbWaiter: ((ByteArray) -> Unit)? = null

    private fun handleFrame(h: P2PWire.FrameHeader, payload: ByteArray, dt: Int) {
        val isMedia = h.commandId == Cmd.VIDEO_FRAME || h.commandId == Cmd.AUDIO_FRAME
        var data = payload
        var openedLevel2 = false
        if (!isMedia) {
            val k2 = level2Key
            if ((h.signCode == 2 || h.signCode == 8) && k2 != null) {
                decryptLevel2(payload, h.signCode, k2)?.let { data = it; openedLevel2 = true }
            } else if (h.signCode > 0 && data.isNotEmpty() && data.size % 16 == 0) {
                try { data = Crypto.aesEcb(false, level1Key, data) } catch (_: Exception) {}
                // The RSA form's key seals what the station sends under it (the SDK tries level 1 only).
                val ecb = level2EcbKey
                if (ecb != null && h.signCode == 2 && (data.isEmpty() || data[0] != '{'.code.toByte())) {
                    try { Crypto.aesEcb(false, ecb, payload).takeIf { it.isNotEmpty() && it[0] == '{'.code.toByte() }?.let { data = it } } catch (_: Exception) {}
                }
            }
        }
        if (h.commandId == Cmd.GATEWAYINFO && h.signCode <= 1) {
            if (level2Key == null && !level2Negotiating) log("[p2p $label] gateway info v${h.version} after ${System.currentTimeMillis() - createdAt} ms")
            onGatewayInfo(data, h.version)
        }
        if (h.commandId == Cmd.DATABASE) {
            val chunk: ByteArray? = when {
                openedLevel2 -> data
                h.signCode > 0 -> {
                    val n = payload.size - payload.size % 16
                    if (n >= 16) try { Crypto.aesEcb(false, level1Key, payload, 0, n) } catch (_: Exception) { null } else null
                }
                gatewayCipherId == 0 -> payload
                else -> null
            }
            if (chunk != null) dbWaiter?.invoke(chunk)
        }
        var json: JsonElement? = null
        if (!isMedia && data.isNotEmpty() && data[0] == '{'.code.toByte()) json = parseJsonOrNull(data.cString())
        if (h.commandId == Cmd.GET_DEVICE_PING && dt == P2PWire.DT_CONTROL && h.channel == 0 && payload.size == 8 && payload.all { it == 0.toByte() }) {
            sendIntString(Cmd.GET_DEVICE_PING, 0, 0, adminUserId, h.channel, signCode = 0)
        }
        val frame = P2PFrame(h.commandId, h.channel, h.signCode, h.version, dt, data, payload, json)
        for (l in frameListeners) {
            try { l(frame) } catch (e: Exception) { log("[p2p $label] listener failed: $e") }
        }
    }

    /** The command's 4-byte result code, for frames that are one (SDK `commandResult`); null otherwise. */
    fun resultCode(f: P2PFrame): Int? {
        if (f.commandId == Cmd.VIDEO_FRAME || f.commandId == Cmd.AUDIO_FRAME || f.json != null) return null
        val padded = ((f.commandId == Cmd.SET_PAYLOAD || f.commandId == Cmd.CONTROL_PAYLOAD) && f.signCode == 0 && f.data.size == 132) ||
            // The camera on/off frame (1035) is answered the same way: the result code padded to 132 bytes.
            ((f.commandId == 1035 || f.commandId == 1217) && f.data.size == 132)
        return if (f.data.size == 4 || padded) f.data.i32le(0) else null
    }

    private fun decryptLevel2(payload: ByteArray, signCode: Int, key: ByteArray): ByteArray? {
        val ctOff = if (signCode == 8) 32 else 28
        if (payload.size < ctOff) return null
        return Crypto.gcmOpen(key, payload, 16, GCM_AAD, payload, 0, payload, ctOff, payload.size - ctOff)
    }

    private fun onGatewayInfo(data: ByteArray, version: Int) {
        if (level2Key != null || level2Negotiating) return
        val resolver = resolveCipher ?: return
        if (data.size >= 4 && data.i32le(0) == -103) {
            log("[p2p $label] gateway info refused level-2")
            gatewayRefused = true
            level2Signal.complete(false)
            return
        }
        gatewayRefused = false
        if (version != 8) {
            // The RSA variant only keys 1350 set-payloads (HomeBase 3 answers v8; a standalone lock may not).
            if (level2EcbKey == null) negotiateRsa(resolver, data.copyOf())
            return
        }
        val cipherId = if (data.size >= 2) data.u16le(0) else 0
        gatewayCipherId = cipherId
        level2Negotiating = true
        val gw = data.copyOf()
        scope.launch {
            try {
                // The envelope carries an HMAC (bytes 97..129): with it, a key that doesn't fit is noticed here
                // rather than as a session whose every command is sealed with a wrong key.
                val hasMac = gw.size - 4 >= 129
                fun open(ecc: String, verify: Boolean): ByteArray? = try {
                    if (gw.size >= 4 + 97) Crypto.eciesUnwrap(gw, 4, minOf(129, gw.size - 4), Crypto.ecPrivateFromHex(ecc), verifyHmac = verify) else null
                } catch (_: Exception) { null }
                var ecc = resolver(cipherId, false)?.ecc
                var plain = ecc?.let { open(it, hasMac) }
                if (plain == null || plain.size < 32) {
                    // The key held (it may be one kept from an earlier run) didn't open it: ask the cloud again, once;
                    // and should the cloud's own key not pass the check either, take it unchecked as before.
                    if (ecc != null) log("[p2p $label] the cipher key held doesn't fit cipher $cipherId: asking the cloud again")
                    ecc = resolver(cipherId, true)?.ecc
                    plain = ecc?.let { open(it, hasMac) ?: open(it, false) }
                }
                if (ecc == null) {
                    log("[p2p $label] no ECC key for cipher $cipherId")
                    level2Signal.complete(false)
                    return@launch
                }
                if (plain == null || plain.size < 32) {
                    log("[p2p $label] level-2 key derivation failed (cipher $cipherId)")
                    level2Signal.complete(false)
                    return@launch
                }
                level2Key = plain.copyOf(32)
                log("[p2p $label] level-2 key ready (cipher $cipherId) after ${System.currentTimeMillis() - createdAt} ms")
                // The SDK asks for the station's param table once level-2 is up.
                sendRawLevel2(STATION_TABLE_QUERY, 0, Cmd.CAMERA_INFO)
                level2Signal.complete(true)
            } catch (e: Exception) {
                log("[p2p $label] level-2 negotiation failed: $e")
                level2Signal.complete(false)
            } finally {
                level2Negotiating = false
            }
        }
    }

    private fun negotiateRsa(resolver: suspend (Int, Boolean) -> CipherKeys?, gw: ByteArray) {
        if (level2Negotiating) return
        level2Negotiating = true
        val cipherId = if (gw.size >= 2) gw.u16le(0) else 0
        gatewayCipherId = cipherId
        scope.launch {
            try {
                var rsa = resolver(cipherId, false)?.rsa
                var key = rsa?.let { runCatching { GatewayRsa.sessionKey(gw, GatewayRsa.privateKey(it)) }.getOrNull() }
                if (key == null && rsa != null) {
                    rsa = resolver(cipherId, true)?.rsa
                    key = rsa?.let { runCatching { GatewayRsa.sessionKey(gw, GatewayRsa.privateKey(it)) }.getOrNull() }
                }
                if (key == null) log("[p2p $label] no RSA set-payload key (cipher $cipherId)")
                else {
                    level2EcbKey = key
                    log("[p2p $label] level-2 set-payload key (RSA, cipher $cipherId) after ${System.currentTimeMillis() - createdAt} ms")
                }
            } catch (e: Exception) {
                log("[p2p $label] RSA negotiation failed: $e")
            } finally {
                level2Negotiating = false
                level2Signal.complete(false)
            }
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Sending

    /** Frame and send one DATA datagram with the next sequence number; retransmitted until ACKed. */
    private fun sendData(commandType: Int, body: ByteArray, reliable: Boolean = true): Boolean {
        val p = peer ?: return false
        val dg: ByteArray
        synchronized(sendLock) {
            val s = seq
            seq = (seq + 1) and 0xffff
            dg = P2PWire.frameMessage(P2PWire.DATA, P2PWire.commandHeader(s, commandType) + body)
            if (reliable) {
                val now = System.currentTimeMillis()
                unacked[s] = Unacked(dg, now, now)
            }
        }
        sendTo(p, dg)
        return true
    }

    fun sendCommand(commandType: Int, channel: Int = 255) = sendData(commandType, P2PWire.voidCommandPayload(channel))

    fun sendStringCommand(commandType: Int, value: String, channel: Int = 255) =
        sendData(commandType, P2PWire.stringCommandPayload(value, channel, level1Key))

    fun sendIntString(commandType: Int, value: Int, valueSub: Int, str: String, channel: Int = 255, signCode: Int = 1) =
        sendData(commandType, P2PWire.intStringCommandPayload(value, valueSub, str, channel, if (signCode == 0) null else level1Key, signCode))

    fun sendStringPair(commandType: Int, a: String, b: String, channel: Int) =
        sendData(commandType, P2PWire.stringPairCommandPayload(a, b, channel, level1Key))

    fun sendRawLevel1(payload: ByteArray, channel: Int, outerCmd: Int) =
        sendData(outerCmd, P2PWire.rawCommandPayload(Crypto.aesEcb(true, level1Key, Crypto.zeroPad16(payload)), channel, 1))

    /** `[tag 16][nonce 12][u32 LE 0x01020300 + n][ciphertext]` (SDK `encryptLevel2`). */
    private fun encryptLevel2(plain: ByteArray): ByteArray? {
        val key = level2Key ?: return null
        val nonce = Crypto.randomBytes(12)
        val (tag, ct) = Crypto.gcmSeal(key, nonce, GCM_AAD, plain)
        val sub = ByteArray(4)
        synchronized(sendLock) { sub.put32le(0, (LEVEL2_SEQ_BASE + level2Seq++).toLong() and 0xffffffffL) }
        return tag + nonce + sub + ct
    }

    fun sendRawLevel2(payload: ByteArray, channel: Int, outerCmd: Int = Cmd.SET_PAYLOAD, signCode: Int = 8, streamId: Int = 0): Boolean {
        val body = encryptLevel2(payload) ?: return false
        return sendData(outerCmd, P2PWire.rawCommandPayload(body, channel, signCode, 8, 0, streamId))
    }

    fun sendRawLevel2(json: String, channel: Int, outerCmd: Int = Cmd.SET_PAYLOAD) = sendRawLevel2(json.toByteArray(), channel, outerCmd)

    /** 1350 envelope `{account_id, cmd, mChannel, mValue3, payload}`, level-2 sealed (SDK `sendControlLevel2`). */
    fun sendControlLevel2(cmd: Int, channel: Int, payload: Any?, mValue3: Int = cmd, streamId: Int = 0): Boolean {
        val value = jsonString(linkedMapOf("account_id" to adminUserId, "cmd" to cmd, "mChannel" to channel, "mValue3" to mValue3, "payload" to payload))
        return sendRawLevel2(value.toByteArray(), channel, Cmd.SET_PAYLOAD, 8, streamId)
    }

    /**
     * A 1350 envelope sealed the way this station takes it (SDK `sendControlLevel2` with `clearOnRefusal`): level 2
     * (AES-GCM) when negotiated; under the RSA form's AES-128-ECB key at sign code 2; or, on a station that refused
     * level 2 and only when [clearOnRefusal], in the clear as the vendor app sends it (`{cmd, payload}` alone, header
     * bytes `[01 00]`, sign code 0). False when it can't be sent.
     */
    fun sendSetPayloadSealed(cmd: Int, channel: Int, payload: Any?, mValue3: Int = cmd, clearOnRefusal: Boolean = false): Boolean {
        if (level2Key != null) return sendControlLevel2(cmd, channel, payload, mValue3)
        val value = jsonString(linkedMapOf("account_id" to adminUserId, "cmd" to cmd, "mChannel" to channel, "mValue3" to mValue3, "payload" to payload))
        level2EcbKey?.let { k -> return sendData(Cmd.SET_PAYLOAD, P2PWire.rawCommandPayload(Crypto.aesEcb(true, k, Crypto.zeroPad16(value.toByteArray())), channel, 2)) }
        if (clearOnRefusal && gatewayRefused) {
            val clear = jsonString(linkedMapOf("cmd" to cmd, "payload" to payload))
            return sendData(Cmd.SET_PAYLOAD, P2PWire.rawCommandPayload(clear.toByteArray(), channel, 0))
        }
        return false
    }

    /**
     * A media start/stop for a HomeBase-attached camera (SDK `sendMediaPayloadLevel2`): the 1350 envelope with
     * `mValue3 = cmd`, level-2 sealed, on stream id `10 + (level2Seq & 127)` for a camera channel.
     */
    fun sendMediaPayloadLevel2(cmd: Int, channel: Int, payload: Any?): Boolean {
        val value = jsonString(linkedMapOf("account_id" to adminUserId, "cmd" to cmd, "mChannel" to channel, "mValue3" to cmd, "payload" to payload))
        val body = encryptLevel2(value.toByteArray()) ?: return false
        val streamId = if (channel == 255 || channel == 0) 0 else 10 + (synchronized(sendLock) { level2Seq } and 127)
        return sendData(Cmd.SET_PAYLOAD, P2PWire.rawCommandPayload(body, channel, 8, 8, 0, streamId))
    }

    /** 1350 envelope, level-1 sealed (SDK `sendSetPayload`), for sessions without a level-2 key. */
    fun sendSetPayloadLevel1(cmd: Int, payload: Any?, channel: Int) {
        val value = jsonString(linkedMapOf("account_id" to adminUserId, "cmd" to cmd, "mChannel" to channel, "mValue3" to 0, "payload" to payload))
        sendData(Cmd.SET_PAYLOAD, P2PWire.stringCommandPayload(value, channel, level1Key))
    }

    /** A 1700 control command `{commandType, data}` on the best available level. */
    fun sendControl(commandType: Int, data: Any?, channel: Int): Boolean {
        val json = jsonString(linkedMapOf("commandType" to commandType, "data" to data))
        return if (level2Key != null) sendRawLevel2(json.toByteArray(), channel, Cmd.CONTROL_PAYLOAD)
        else sendStringCommand(Cmd.CONTROL_PAYLOAD, json, channel)
    }

    /** CMD_DATABASE / CMD_DATABASE_IMAGE requests ride a level-1 string payload (or clear on cipher 0). */
    fun sendDatabase(value: String, channel: Int) {
        if (level2Key == null && gatewayCipherId == 0) sendData(Cmd.SET_PAYLOAD, P2PWire.rawCommandPayload(value.toByteArray(), channel, 0, 1, nextClearCount(), 0))
        else sendData(Cmd.SET_PAYLOAD, P2PWire.stringCommandPayload(value, channel, level1Key))
    }

    private var clearCount = 0
    private fun nextClearCount(): Int { clearCount = clearCount % 255 + 1; return clearCount }

    // ---- station database (one read at a time per session) ----

    private val dbLock = kotlinx.coroutines.sync.Mutex()

    /**
     * Read a station table: CMD_DATABASE (1306) inside a 1350 envelope `{account_id, cmd:1306, mChannel, mValue3:0,
     * payload:{cmd: innerCmd, table, payload: query, transaction}}`. The answer arrives in chunks; the first complete
     * `{… "data": [...]}` object wins (SDK `readDatabase` / `firstTableRows`).
     */
    suspend fun readDatabase(table: String?, innerCmd: Int, query: Any?, timeoutMs: Long = 15_000): List<JsonElement> = dbLock.withLockCompat {
        if (level2Key == null) awaitLevel2(8_000)
        // The last read timed out: its answer may still be on the way. Let it pass before asking again, or this
        // read would take it for its own.
        val quiet = dbTimedOutAt + 1_500 - System.currentTimeMillis()
        if (quiet > 0) kotlinx.coroutines.delay(quiet)
        val done = CompletableDeferred<List<JsonElement>>()
        val acc = java.io.ByteArrayOutputStream()
        var chunks = 0
        // Text or zlib is decided once, from the answer's first two bytes. A compressed answer (`res_unzip: 0`) is
        // inflated as it comes by one Inflater (complete once it reaches its end), not again from the start per chunk.
        val kind = java.util.concurrent.atomic.AtomicInteger(KIND_UNKNOWN)
        val zlib = java.util.concurrent.atomic.AtomicReference<DatabaseText.ZlibText?>()
        fun settle(r: DatabaseText.Result?) {
            when (r) {
                is DatabaseText.Rows -> done.complete(r.rows)
                is DatabaseText.Refused -> done.completeExceptionally(IllegalStateException("$table refused: ${r.code}"))
                null -> {}
            }
        }
        dbWaiter = dbWaiter@{ chunk ->
            chunks++
            when (kind.get()) {
                KIND_ZLIB -> {
                    zlib.get()?.push(chunk)?.let { settle(DatabaseText.firstTableRows(it)) }
                    return@dbWaiter
                }
                KIND_TEXT -> acc.write(chunk)
                else -> {
                    acc.write(chunk)
                    if (acc.size() < 2) return@dbWaiter
                    val head = acc.toByteArray()
                    if (DatabaseText.looksZlib(head)) {
                        val z = DatabaseText.ZlibText().also { zlib.set(it) }
                        kind.set(KIND_ZLIB)
                        acc.reset()
                        z.push(head)?.let { settle(DatabaseText.firstTableRows(it)) }
                        return@dbWaiter
                    }
                    kind.set(KIND_TEXT)
                }
            }
            // Re-parsing everything so far on every chunk is quadratic on a big day (and runs on the pump thread):
            // try only when this chunk could close the object, or now and then in case it ends in padding.
            var end = chunk.size - 1
            while (end >= 0 && (chunk[end].toInt() and 0xFF).let { it == 0 || it == 0x20 || it == 0x0A || it == 0x0D || it == 0x09 }) end--
            val mayClose = end >= 0 && (chunk[end] == '}'.code.toByte() || chunk[end] == ']'.code.toByte())
            if (mayClose || chunks % 16 == 0) settle(DatabaseText.firstTableRows(String(acc.toByteArray(), Charsets.UTF_8)))
        }
        try {
            val inner = linkedMapOf<String, Any?>("cmd" to innerCmd)
            if (table != null) inner["table"] = table
            if (query != null) inner["payload"] = query
            inner["transaction"] = System.currentTimeMillis().toString()
            sendDatabase(jsonString(linkedMapOf("account_id" to adminUserId, "cmd" to Cmd.DATABASE, "mChannel" to 255, "mValue3" to 0, "payload" to inner)), 255)
            // Wait, and every half second of quiet look at what's arrived ourselves (in case the last chunk didn't
            // end in a brace, so the waiter never tried it).
            val deadline = System.currentTimeMillis() + timeoutMs
            var rows: List<JsonElement>? = null
            while (rows == null && System.currentTimeMillis() < deadline) {
                rows = withTimeoutOrNull(minOf(500L, maxOf(1L, deadline - System.currentTimeMillis()))) { done.await() }
                if (rows == null && kind.get() == KIND_TEXT) when (val r = DatabaseText.firstTableRows(String(acc.toByteArray(), Charsets.UTF_8))) {
                    is DatabaseText.Rows -> rows = r.rows
                    is DatabaseText.Refused -> throw IllegalStateException("$table refused: ${r.code}")
                    null -> {}
                }
            }
            rows ?: run {
                dbTimedOutAt = System.currentTimeMillis()
                throw IllegalStateException("${stationSn.takeLast(4)} sent no complete $table")
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            if (!done.isCompleted) dbTimedOutAt = System.currentTimeMillis()
            throw e
        } finally {
            dbWaiter = null
            zlib.get()?.close()
        }
    }

    @Volatile private var dbTimedOutAt = 0L

    /** One stored image (CMD_DATABASE_IMAGE 1308): the answer is JSON `{file, content: base64}`. */
    suspend fun requestImage(file: String, timeoutMs: Long = 15_000): ByteArray {
        val done = CompletableDeferred<ByteArray>()
        val l: (P2PFrame) -> Unit = { f ->
            if (f.commandId == Cmd.DATABASE_IMAGE) {
                val j = f.json
                val content = j["content"].str
                val name = j["file"].str ?: ""
                if (content != null && (name.isEmpty() || name == file)) {
                    try { done.complete(base64Lenient(content)) } catch (e: Exception) { done.completeExceptionally(e) }
                }
            }
        }
        frameListeners += l
        try {
            sendDatabase(jsonString(linkedMapOf("account_id" to adminUserId, "cmd" to Cmd.DATABASE_IMAGE, "mChannel" to 0, "payload" to listOf(mapOf("file" to file)), "transaction" to file)), 0)
            return withTimeoutOrNull(timeoutMs) { done.await() } ?: throw IllegalStateException("the station sent no image")
        } finally {
            frameListeners -= l
        }
    }

    @Volatile private var stopReason: String? = null

    override fun close() = close("closed by the app")

    fun close(reason: String) {
        if (!closed.compareAndSet(false, true)) return
        closeReason = reason
        val end = P2PWire.frameMessage(P2PWire.END)
        try {
            sender.execute { peer?.let { try { socket.send(DatagramPacket(end, end.size, it)) } catch (_: Exception) {} } }
        } catch (_: Exception) {}
        sender.shutdown()
        // The socket closes once queued sends (and the END) are out; never block the caller for it.
        Thread({
            try { sender.awaitTermination(500, java.util.concurrent.TimeUnit.MILLISECONDS) } catch (_: Exception) {}
            try { socket.close() } catch (_: Exception) {}
        }, "p2p-close-$label").apply { isDaemon = true }.start()
        scope.cancel()
        lanTurn?.leave()
        connectedSignal.complete(Unit)
        level2Signal.complete(false)
        log("[p2p $label] closed: $reason (connected: ${peer != null}, level-2: ${level2Key != null}, ${System.currentTimeMillis() - createdAt} ms after start)")
        for (l in closeListeners) try { l() } catch (_: Exception) {}
    }

    companion object {
        /** Datagrams held behind a hole before it's given up on (the video window is 700 ms). */
        const val REORDER_CAP = 128
        /** Close reason when the OS refuses to send to the LAN (Android's local network permission). */
        /** The LAN gets this head start before the cloud lookup (a LAN answer takes ~0.3 s). */
        const val CLOUD_DELAY_NS = 1_200_000_000L
        /**
         * Also try a relay once the direct punch hasn't connected this long after the lookup servers accepted (a punch
         * that works connects within a second or two; on an IPv6-only carrier with 464XLAT it never does).
         */
        const val RELAY_AFTER_NS = 2_500_000_000L
        /** On mobile data (carrier NAT, often IPv6-only: punching seldom works), the relay starts alongside sooner. */
        const val RELAY_AFTER_CELL_NS = 800_000_000L
        /** A relay handshake step that gets no answer this long is stuck: start over with another relay. */
        const val RELAY_STEP_TIMEOUT_NS = 4_000_000_000L
        const val LOCAL_NETWORK_BLOCKED = "this phone blocked the app from the local network (allow Nearby devices / local network access for eufyx)"
        /** Log every datagram received before the handshake completes (diagnosing firewalls/NAT). */
        private val DEBUG_P2P = try { System.getenv("EUFY_DEBUG_P2P") != null } catch (_: Exception) { false }
        val GCM_AAD = "eufy security".toByteArray()
        const val LEVEL2_SEQ_BASE = 16909056L
        /** How long the LAN shortcut waits for the station's first ACK/DATA before falling back to CHECK_CAM. */
        const val FAST_CONFIRM_NS = 500_000_000L
        /** EUFY_NO_FAST_LAN=1 turns the LAN shortcut off (for comparing, or a station that minds). */
        private val FAST_LAN = try { System.getenv("EUFY_NO_FAST_LAN") == null } catch (_: Exception) { true }
        val STATION_TABLE_QUERY = "ff00000087030000".unhex()
        /** What a database answer turned out to be (from its first bytes). */
        private const val KIND_UNKNOWN = 0
        private const val KIND_TEXT = 1
        private const val KIND_ZLIB = 2
    }
}

/** `Mutex.withLock` without the import dance (kotlinx.coroutines.sync.withLock is inline). */
internal suspend inline fun <T> kotlinx.coroutines.sync.Mutex.withLockCompat(block: () -> T): T {
    lock()
    try {
        return block()
    } finally {
        unlock()
    }
}

/** Parsing the station database's chunked JSON answer (SDK `firstTableRows` / `closingBrace`). */
internal object DatabaseText {
    sealed interface Result
    class Rows(val rows: List<JsonElement>) : Result
    class Refused(val code: Int) : Result

    /** A zlib header (0x78 + a valid flag byte), which no JSON answer starts with. */
    fun looksZlib(b: ByteArray): Boolean = b.size >= 2 && b[0] == 0x78.toByte() && (((b[0].toInt() and 0xff) shl 8) or (b[1].toInt() and 0xff)) % 31 == 0

    /** The inflated text of a complete zlib stream; null while it's incomplete or when it isn't one. */
    fun inflate(b: ByteArray): String? {
        val inf = java.util.zip.Inflater()
        return try {
            inf.setInput(b)
            val out = java.io.ByteArrayOutputStream(b.size * 8)
            val buf = ByteArray(64 * 1024)
            while (!inf.finished()) {
                val n = inf.inflate(buf)
                if (n == 0 && (inf.needsInput() || inf.needsDictionary())) return null
                out.write(buf, 0, n)
                if (out.size() > 64 * 1024 * 1024) return null
            }
            String(out.toByteArray(), Charsets.UTF_8)
        } catch (_: Exception) {
            null
        } finally {
            inf.end()
        }
    }

    /** A zlib answer inflated chunk by chunk with one [java.util.zip.Inflater]; [close] when done with it. */
    class ZlibText : AutoCloseable {
        private val inf = java.util.zip.Inflater()
        private val out = java.io.ByteArrayOutputStream()
        private val buf = ByteArray(64 * 1024)
        private var failed = false

        /** Feed the next chunk: the whole text once the stream has ended (once), else null (incomplete or broken). */
        @Synchronized
        fun push(chunk: ByteArray): String? {
            if (failed || inf.finished()) return null
            try {
                inf.setInput(chunk)
                while (!inf.finished()) {
                    val n = inf.inflate(buf)
                    if (n == 0) {
                        if (inf.needsInput()) return null // the rest is in a later chunk
                        failed = true // a preset dictionary, or no progress: not an answer we can read
                        return null
                    }
                    out.write(buf, 0, n)
                    if (out.size() > 64 * 1024 * 1024) { failed = true; return null }
                }
                return String(out.toByteArray(), Charsets.UTF_8)
            } catch (_: Exception) {
                failed = true
                return null
            }
        }

        @Synchronized
        override fun close() { failed = true; inf.end() }
    }

    fun firstTableRows(text: String): Result? {
        var start = text.indexOf('{')
        while (start >= 0) {
            val end = closingBrace(text, start)
            if (end < 0) return null
            val parsed = parseJsonOrNull(text.substring(start, end + 1))
            if (parsed != null) {
                val ret = parsed["mIntRet"].int
                if (ret != null && ret != 0) return Refused(ret)
                val data = parsed["data"]
                if (data.str == "[]" || data.str == "") return Rows(emptyList())
                data.arr?.let { return Rows(it) }
            }
            start = text.indexOf('{', start + 1)
        }
        return null
    }

    fun closingBrace(text: String, start: Int): Int {
        var depth = 0
        var inString = false
        var escaped = false
        for (i in start until text.length) {
            val c = text[i]
            if (inString) {
                if (escaped) escaped = false
                else if (c == '\\') escaped = true
                else if (c == '"') inString = false
                continue
            }
            when (c) {
                '"' -> inString = true
                '{' -> depth++
                '}' -> if (--depth == 0) return i
            }
        }
        return -1
    }
}

private fun InetAddress.isBroadcast(): Boolean = address.let { it.size == 4 && it[3] == 0xFF.toByte() }
