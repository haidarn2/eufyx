package dev.eufyfix.core.direct

import dev.eufyfix.core.api.AutoLock
import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.LockResult
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.ConcurrentHashMap

/**
 * Smart locks that are their own station (T8506): lock/unlock and auto-lock through the `ff09` frame in a `1940`
 * TRANSFER_PAYLOAD pass-through (SDK `sendFf09Actuate`, `sendFf09Autolock`, `getAutoLockState`).
 *
 * Each command opens its own short P2P session to the lock and closes it afterwards (the lock runs on batteries:
 * nothing is kept open). How the envelope is sealed follows the lock's CMD_GATEWAYINFO answer
 * ([P2PSession.sendSetPayloadSealed]): T8506 locks refuse level 2 and take the envelope in the clear (SDK
 * `CLEAR_FF09_MODELS`). Like the SDK, the frame goes out five times 200 ms apart (unacknowledged datagrams); the
 * lock answers with its own `1940` frame whose `time` is the command's, carrying a status byte (0 = done).
 *
 * The state shown in the app is the cloud's param 6000 ("4" locked, "3" unlocked) plus pushes; after a command the
 * app re-reads the device list.
 */
internal class LockControl(private val b: DirectBackend) {
    private val busy = ConcurrentHashMap<String, Mutex>()

    private fun identity(info: DeviceInfo): LockFrames.Identity {
        val m = info.raw["member"]
        val admin = m["admin_user_id"].str ?: info.adminUserId ?: throw IllegalStateException("the lock's record has no owner id")
        val short = m["short_user_id"].str?.takeIf { Regex("^([0-9a-fA-F]{2})+$").matches(it) } ?: "0000"
        // The name the lock logs the action under (eufy's script passes the app's user name; the SDK the e-mail's local part).
        val user = LockFrames.cleanUsername(m["action_user_name"].str, m["nick_name"].str)
        return LockFrames.Identity(admin, short, user, info.sn)
    }

    private fun mode(s: P2PSession) = when {
        s.hasLevel2Key -> "level 2"
        s.hasLevel2EcbKey -> "RSA set-payload key"
        s.gatewayRefused -> "in the clear (the lock refused level 2)"
        else -> "no key"
    }

    private suspend fun <T> withSession(sn: String, block: suspend (s: P2PSession, channel: Int, id: LockFrames.Identity) -> T): T {
        val info = b.info(sn)
        require(info.device.kind == DeviceKind.LOCK) { "${info.device.name} is not a lock" }
        require(!info.attached) { "only locks that are their own station are supported" }
        val id = identity(info)
        val channel = info.channel ?: 0
        return busy.getOrPut(sn) { Mutex() }.withLock {
            val s = b.stations.newSession(b.stationAddr(sn), "${sn.takeLast(4)}/lock").start()
            try {
                s.awaitConnected()
                s.awaitLevel2(10_000)
                b.log("[lock ${sn.takeLast(4)}] session ${s.path ?: "?"}, sending ${mode(s)}")
                block(s, channel, id)
            } finally {
                s.close("lock command done")
            }
        }
    }

    /**
     * Send one frame and wait for the lock's answer to it (matched by `time`); null when none came in [timeoutMs].
     * Throws when the session can't carry it at all.
     */
    private suspend fun transfer(s: P2PSession, channel: Int, frame: LockFrames.Frame, id: LockFrames.Identity, timeoutMs: Long): LockFrames.Reply? {
        val got = CompletableDeferred<LockFrames.Reply>()
        val l: (P2PFrame) -> Unit = { f ->
            val j = f.json
            val p = j["payload"]
            if (j["cmd"].int == LockFrames.CMD_TRANSFER_PAYLOAD && p is kotlinx.serialization.json.JsonObject) {
                val lp = p["lock_payload"].str
                val t = LockFrames.replyKeyTime(p["time"]?.toPlain())
                if (lp != null && t == frame.keyTime) {
                    try {
                        got.complete(LockFrames.parseReply(LockFrames.decrypt(lp, t, id.adminUserId, id.deviceSn)))
                    } catch (e: Exception) {
                        b.log("[lock ${id.deviceSn.takeLast(4)}] an answer didn't open: ${e.message}")
                    }
                }
            }
        }
        s.frameListeners += l
        try {
            var sent = false
            for (i in 0 until SENDS) {
                if (s.sendSetPayloadSealed(LockFrames.CMD_TRANSFER_PAYLOAD, channel, frame.envelopePayload(), mValue3 = 0, clearOnRefusal = true)) sent = true
                if (got.isCompleted) break
                delay(200)
            }
            if (!sent) throw IllegalStateException("the lock's session can't carry the command (${mode(s)})")
            return withTimeoutOrNull(timeoutMs) { got.await() }
        } finally {
            s.frameListeners -= l
        }
    }

    private fun now() = System.currentTimeMillis() / 1000
    private fun nonce() = java.util.concurrent.ThreadLocalRandom.current().nextInt(100)

    suspend fun lockDoor(sn: String, lock: Boolean): LockResult = withSession(sn) { s, ch, id ->
        val frame = LockFrames.onOff(id, lock, now(), nonce())
        val r = transfer(s, ch, frame, id, ANSWER_MS)
        val what = if (lock) "lock" else "unlock"
        when {
            r == null -> LockResult(false, null, "Sent the $what command; the lock didn't confirm it. Check its state.")
            r.status == 0 -> LockResult(true, 0, if (lock) "Locked" else "Unlocked")
            else -> LockResult(false, r.status, "The lock refused to $what (code ${r.status})")
        }.also { b.log("[lock ${sn.takeLast(4)}] $what: ${it.message}") }
    }

    private suspend fun readBlock(s: P2PSession, ch: Int, id: LockFrames.Identity): LockFrames.AutoLockBlock {
        val q = LockFrames.getSettings(id.adminUserId, id.deviceSn, now(), nonce())
        val r = transfer(s, ch, q, id, ANSWER_MS) ?: throw IllegalStateException("the lock didn't answer the settings read")
        return LockFrames.autoLock(r)
    }

    suspend fun autoLock(sn: String): AutoLock = withSession(sn) { s, ch, id ->
        readBlock(s, ch, id).let { AutoLock(it.enabled, it.delaySeconds) }
    }

    /** Read-modify-write (SDK `sendFf09Autolock`): the schedule fields go back as the lock reported them. */
    suspend fun setAutoLock(sn: String, enabled: Boolean, delaySeconds: Int): AutoLock = withSession(sn) { s, ch, id ->
        require(delaySeconds in 1..65535) { "delay out of range" }
        val cur = readBlock(s, ch, id)
        val set = LockFrames.setAutoLock(id.adminUserId, id.deviceSn, enabled, delaySeconds, cur.a7, cur.a8, now(), nonce(), schedule = cur.schedule)
        val r = transfer(s, ch, set, id, ANSWER_MS)
        if (r != null && r.status != 0) throw CommandRefusedException("the lock refused the auto-lock change (code ${r.status})", r.status)
        delay(500)
        readBlock(s, ch, id).let { AutoLock(it.enabled, it.delaySeconds) }.also {
            b.log("[lock ${sn.takeLast(4)}] auto-lock now ${if (it.enabled) "on, ${it.delaySeconds} s" else "off"}")
        }
    }

    companion object {
        /** SDK `DIRECT_CMD_SENDS`. */
        const val SENDS = 5
        /** eufy's script waits 15 s for the lock (its parsers' `timeout: 15`). */
        const val ANSWER_MS = 15_000L
    }
}
