package dev.eufyfix.core.direct.push

import java.io.BufferedInputStream
import java.io.DataOutputStream
import java.io.InputStream
import java.net.InetSocketAddress
import java.net.SocketTimeoutException
import java.util.concurrent.CopyOnWriteArrayList
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/** One data message from MCS: its `app_data` pairs, Google's id for it, and when it was sent (ms). */
class McsData(val appData: Map<String, String>, val persistentId: String?, val sentMs: Long?)

/**
 * Google's MCS connection (mtalk.google.com:5228), logged in with a check-in's device id and secret: it carries
 * the pushes. A port of the SDK's `PushClient`: version 41 + LoginRequest, framed messages after that (tag byte +
 * varint length + protobuf), a heartbeat every 5 minutes, and reconnection with backoff. Received message ids are
 * reported back at the next login (Google's acknowledgement), so a message isn't delivered twice.
 */
class McsClient(
    private val creds: PushCreds,
    /** Ids received since the last login (persisted by the caller so a restart still acknowledges them). */
    initialPersistentIds: List<String>,
    private val log: (String) -> Unit,
    private val onIdsChanged: (List<String>) -> Unit,
    private val onConnected: (Boolean) -> Unit = {},
    private val onMessage: (McsData) -> Unit,
) {
    private val persistentIds = CopyOnWriteArrayList(initialPersistentIds)
    @Volatile private var stopped = false
    @Volatile private var socket: SSLSocket? = null
    private val writeLock = Any()
    private var out: DataOutputStream? = null
    @Volatile private var lastRxMs = 0L
    @Volatile var connected = false
        private set
    private var thread: Thread? = null

    fun start() {
        if (thread != null) return
        thread = Thread({ loop() }, "mcs").apply { isDaemon = true; start() }
    }

    fun stop() {
        stopped = true
        runCatching { socket?.close() }
        thread?.interrupt()
    }

    /** Drop the connection and reconnect now (the phone changed networks: the old socket is dead). */
    fun reconnectNow() {
        backoffMs = 0
        runCatching { socket?.close() }
        thread?.interrupt()
    }

    @Volatile private var backoffMs = 0L

    private fun loop() {
        var loginFailures = 0
        while (!stopped) {
            try {
                session { loginFailures = 0; backoffMs = 0 }
            } catch (e: LoginRejected) {
                loginFailures++
                // Right after a check-in Google often answers "wrong secret" a few times; it settles.
                log("[push] MCS login rejected (${e.message}), try $loginFailures")
            } catch (e: Exception) {
                if (!stopped) log("[push] MCS connection lost: ${e.message ?: e.javaClass.simpleName}")
            } finally {
                setConnected(false)
                runCatching { socket?.close() }
                socket = null
            }
            if (stopped) break
            backoffMs = when {
                backoffMs == 0L -> 5_000
                backoffMs < 60_000 -> backoffMs + 10_000
                else -> minOf(backoffMs + 60_000, 600_000)
            }
            try { Thread.sleep(backoffMs) } catch (_: InterruptedException) {}
        }
    }

    private fun setConnected(v: Boolean) {
        if (connected == v) return
        connected = v
        onConnected(v)
    }

    private class LoginRejected(msg: String) : Exception(msg)

    private fun session(onLoggedIn: () -> Unit) {
        val s = SSLSocketFactory.getDefault().createSocket() as SSLSocket
        socket = s
        // Hostname-based connect sets SNI (without it Google presents a self-signed certificate).
        s.connect(InetSocketAddress(HOST, PORT), 15_000)
        s.keepAlive = true
        s.soTimeout = 60_000
        s.startHandshake()
        val o = DataOutputStream(s.outputStream.buffered())
        synchronized(writeLock) { out = o }
        val ids = persistentIds.toList()
        val login = loginRequest(ids)
        synchronized(writeLock) {
            o.write(MCS_VERSION); o.write(TAG_LOGIN_REQUEST); writeVarint(o, login.size); o.write(login); o.flush()
        }
        val input = BufferedInputStream(s.inputStream)
        val version = input.read()
        if (version < 38) throw java.io.IOException("unexpected MCS version $version")
        lastRxMs = System.currentTimeMillis()
        var lastPingMs = System.currentTimeMillis()
        while (!stopped) {
            val tag = try {
                input.read()
            } catch (_: SocketTimeoutException) {
                // Idle: our heartbeat every 5 minutes; nothing at all for 6 means the link is dead.
                val now = System.currentTimeMillis()
                if (now - lastRxMs > 6 * 60_000) throw java.io.IOException("no traffic for 6 minutes")
                if (now - lastPingMs > 5 * 60_000) { send(TAG_HEARTBEAT_PING, ByteArray(0)); lastPingMs = now }
                continue
            }
            if (tag < 0) throw java.io.IOException("closed by Google")
            val size = readVarint(input)
            val body = ByteArray(size)
            readFully(input, body)
            lastRxMs = System.currentTimeMillis()
            if (System.currentTimeMillis() - lastPingMs > 5 * 60_000) { send(TAG_HEARTBEAT_PING, ByteArray(0)); lastPingMs = System.currentTimeMillis() }
            when (tag) {
                TAG_LOGIN_RESPONSE -> {
                    val m = ProtoMessage.parse(body)
                    val err = m.message(3)
                    if (err != null) throw LoginRejected(err.string(2) ?: "code ${err.long(1)}")
                    // The ids we reported are acknowledged now.
                    persistentIds.removeAll(ids.toSet())
                    onIdsChanged(persistentIds.toList())
                    setConnected(true)
                    onLoggedIn()
                    log("[push] connected to Google (MCS)")
                }
                TAG_HEARTBEAT_PING -> {
                    val m = ProtoMessage.parse(body)
                    send(TAG_HEARTBEAT_ACK, ProtoWriter().apply { m.long(2)?.let { int(2, it) } }.toByteArray())
                }
                TAG_CLOSE -> throw java.io.IOException("Google closed the connection")
                // One message we can't read mustn't drop the connection (it would come again on every reconnect).
                TAG_DATA_MESSAGE -> try { onData(ProtoMessage.parse(body)) } catch (e: Exception) { log("[push] unreadable message skipped: ${e.message}") }
                else -> Unit // acks, iq stanzas, presence: nothing to do
            }
        }
    }

    private fun onData(m: ProtoMessage) {
        val pid = m.string(9)
        if (pid != null) {
            if (pid in persistentIds) return // already had it (sent again before our ack)
            persistentIds += pid
            // Bounded (they're all sent back at the next login): the oldest are long acknowledged.
            while (persistentIds.size > 200) persistentIds.removeAt(0)
            onIdsChanged(persistentIds.toList())
        }
        val data = LinkedHashMap<String, String>()
        for (kv in m.messages(7)) {
            val k = kv.string(1) ?: continue
            data[k] = kv.string(2) ?: ""
        }
        try {
            onMessage(McsData(data, pid, m.long(18)))
        } catch (e: Exception) {
            log("[push] message handler failed: ${e.message}")
        }
    }

    private fun send(tag: Int, body: ByteArray): Unit = synchronized(writeLock) {
        val o = out ?: return
        o.write(tag); writeVarint(o, body.size); o.write(body); o.flush()
    }

    private fun loginRequest(ids: List<String>): ByteArray {
        val idHex = creds.androidId.toULong().toString(16)
        return ProtoWriter().apply {
            string(1, "chrome-63.0.3234.0")
            string(2, "mcs.android.com")
            string(3, creds.androidId)
            string(4, creds.androidId)
            string(5, creds.securityToken)
            string(6, "android-$idHex")
            message(8) { string(1, "new_vc"); string(2, "1") }
            for (id in ids) string(10, id)
            bool(12, false)
            bool(14, true)
            int(16, 2) // auth service: ANDROID_ID
            int(17, 1) // network type
        }.toByteArray()
    }

    private fun writeVarint(o: DataOutputStream, v: Int) {
        var x = v
        while (x and 0x7F.inv() != 0) { o.write((x and 0x7F) or 0x80); x = x ushr 7 }
        o.write(x)
    }

    private fun readVarint(i: InputStream): Int {
        var r = 0
        var shift = 0
        while (true) {
            val b = i.read()
            if (b < 0) throw java.io.IOException("closed mid-frame")
            r = r or ((b and 0x7F) shl shift)
            if (b and 0x80 == 0) break
            shift += 7
            if (shift > 28) throw java.io.IOException("bad frame length")
        }
        if (r > 4 * 1024 * 1024) throw java.io.IOException("frame too large ($r bytes)")
        return r
    }

    private fun readFully(i: InputStream, b: ByteArray) {
        var n = 0
        while (n < b.size) {
            val r = try {
                i.read(b, n, b.size - n)
            } catch (e: SocketTimeoutException) {
                // A link that stalls mid-frame is as dead as a silent one.
                if (System.currentTimeMillis() - lastRxMs > 6 * 60_000) throw java.io.IOException("stalled mid-frame")
                continue
            }
            if (r < 0) throw java.io.IOException("closed mid-frame")
            n += r
        }
    }

    companion object {
        const val HOST = "mtalk.google.com"
        const val PORT = 5228
        const val MCS_VERSION = 41
        const val TAG_HEARTBEAT_PING = 0
        const val TAG_HEARTBEAT_ACK = 1
        const val TAG_LOGIN_REQUEST = 2
        const val TAG_LOGIN_RESPONSE = 3
        const val TAG_CLOSE = 4
        const val TAG_DATA_MESSAGE = 8
    }
}
