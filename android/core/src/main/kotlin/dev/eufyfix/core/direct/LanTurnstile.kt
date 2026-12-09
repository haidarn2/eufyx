package dev.eufyfix.core.direct

import java.net.InetSocketAddress
import java.util.concurrent.atomic.AtomicLong

/**
 * Our sessions to one station take turns at the LAN lookup.
 *
 * A HomeBase 3 gives LOCAL_LOOKUPs that arrive in the same millisecond the same session port, and only one session
 * can have it: the others answered it with P2P_RDY, heard nothing, fell back to CHECK_CAM after 500 ms and looked up
 * again, often colliding again (a grid of four ready at 0.1, 1.7 and 2.2 s; a player's control session once at
 * 7.6 s). It also seems to leave further lookups unanswered for ~0.5 s after answering one (inferred from log timing,
 * not probed). So one session at a time sends LAN lookups to a station, until it has its answer; live views go first,
 * then the control session, then the spare. Only the LAN lookup waits its turn: the cloud lookup, the punch and the
 * relay never do, so away from home nothing is slower.
 *
 * The turn is never kept by a session that stopped asking (connected another way, closed, its pump gone), nor held
 * longer than [MAX_HOLD_NS] while others wait (a station that doesn't answer on this network).
 *
 * As a backstop, each session claims the port its lookup answer names: an answer naming a port another of ours
 * already claimed is ignored (the session keeps looking) instead of being answered.
 */
internal class LanTurnstile {
    /** Which kind of session asks: earlier kinds go first. */
    enum class Kind { MEDIA, CONTROL, SPARE }

    private class Entry(val id: Long, val kind: Kind, var order: Long, val joinedNs: Long, var askedNs: Long)
    private class Holder(val e: Entry, val sinceNs: Long)

    private val next = AtomicLong()
    private val lock = Any()
    private var holder: Holder? = null
    private val waiting = ArrayList<Entry>()
    private val claims = HashMap<Long, InetSocketAddress>()

    /** A place for a new session. Its number orders it among sessions of the same kind (first made, first served). */
    fun join(kind: Kind): Turn = Turn(next.getAndIncrement(), kind)

    /** One session's place at the station's turnstile. */
    inner class Turn internal constructor(private val id: Long, private val kind: Kind) {
        /**
         * Whether this session may send its LAN lookups now (`nowNs`: [System.nanoTime]). Asked on every timer tick
         * while it looks: the first ask puts it in line, and one that stops asking loses its place.
         */
        fun mayLook(nowNs: Long): Boolean = mayLook(id, kind, nowNs)
        /** It has its answer, or connected another way: the next session's turn. */
        fun done() { done(id) }
        /** Take the station port a lookup answer named; false when another of our sessions already has it. */
        fun claim(addr: InetSocketAddress): Boolean = claim(id, addr)
        /** The session closed: its turn, its place in line and its port go. */
        fun leave() { leave(id) }
    }

    private fun mayLook(id: Long, kind: Kind, now: Long): Boolean = synchronized(lock) {
        val h = holder
        if (h != null && h.e.id == id) h.e.askedNs = now
        else waiting.firstOrNull { it.id == id }?.let { it.askedNs = now } ?: waiting.add(Entry(id, kind, id, now, now))
        if (h != null) {
            if (now - h.sinceNs < MAX_HOLD_NS && now - h.e.askedNs < GONE_AFTER_NS) return h.e.id == id
            // Held too long: back in line, behind the others of its kind. Stopped asking: let go.
            holder = null
            if (now - h.e.askedNs < GONE_AFTER_NS) waiting.add(h.e.also { it.order = next.getAndIncrement() })
        }
        waiting.removeAll { now - it.askedNs >= GONE_AFTER_NS }
        val e = waiting.filter { it.kind == Kind.MEDIA || now - it.joinedNs >= JOIN_GRACE_NS }
            .minWithOrNull(compareBy<Entry>({ it.kind }, { it.order })) ?: return false
        waiting.remove(e)
        holder = Holder(e, now)
        e.id == id
    }

    private fun done(id: Long) {
        synchronized(lock) {
            if (holder?.e?.id == id) holder = null
            waiting.removeAll { it.id == id }
        }
    }

    private fun claim(id: Long, addr: InetSocketAddress): Boolean = synchronized(lock) {
        if (claims.any { (k, a) -> k != id && a == addr }) return false
        claims[id] = addr
        true
    }

    private fun leave(id: Long) {
        synchronized(lock) {
            done(id)
            claims.remove(id)
        }
    }

    companion object {
        /**
         * The longest a session keeps the turn while others wait: the station's quiet time after an answer (~0.5 s)
         * plus a lookup interval (100 ms), with room to spare.
         */
        const val MAX_HOLD_NS = 800_000_000L
        /** A session that hasn't asked for this long has stopped looking (the pump asks every 10–20 ms while it looks). */
        private const val GONE_AFTER_NS = 250_000_000L
        /**
         * A control session or spare waits this long before taking a free turn, so a live view started alongside it
         * (the player opened with no control session yet) goes first.
         */
        const val JOIN_GRACE_NS = 20_000_000L
    }
}
