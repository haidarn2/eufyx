package dev.eufyfix.core.tools

import dev.eufyfix.core.api.SessionStore
import dev.eufyfix.core.direct.Cmd
import dev.eufyfix.core.direct.Crypto
import dev.eufyfix.core.direct.DirectBackend
import dev.eufyfix.core.direct.P2PFrame
import dev.eufyfix.core.direct.P2PSession
import dev.eufyfix.core.direct.P2PWire
import dev.eufyfix.core.direct.StationDb
import dev.eufyfix.core.direct.Stations
import dev.eufyfix.core.direct.VideoHeader
import dev.eufyfix.core.direct.get
import dev.eufyfix.core.direct.hex
import dev.eufyfix.core.direct.i32le
import dev.eufyfix.core.direct.int
import dev.eufyfix.core.direct.jsonString
import dev.eufyfix.core.direct.parseJsonOrNull
import dev.eufyfix.core.direct.str
import dev.eufyfix.core.direct.u8
import dev.eufyfix.core.direct.u16be
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetSocketAddress
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.util.concurrent.ConcurrentLinkedQueue

/**
 * Read-only measurements against the real HomeBase (research probe; `probe research <what> …`). Nothing here changes a
 * device, station or account setting: it connects, starts/stops streams, reads the event database, pictures and
 * recordings, and times them. Secrets (keys, ids) are never printed.
 */
internal object Research {
    private val T0 = System.nanoTime()
    private fun ms(): Long = (System.nanoTime() - T0) / 1_000_000
    private fun out(s: String) = println("%7d  %s".format(ms(), s.replace(Regex("[A-Fa-f0-9]{24,}"), "***")))

    /** EUFY_FAST=1 (with EUFY_DEBUG_P2P=1): sessions answer the lookup with P2P_RDY (0x42) and count as connected at once. */
    private val FAST = System.getenv("EUFY_FAST") != null
    private val fastSessions = java.util.concurrent.ConcurrentHashMap<String, P2PSession>()
    private fun fastHook(line: String) {
        val m = Regex("""\[p2p (\S+)\] <<< ([0-9.]+):(\d+) type=41""").find(line) ?: return
        val s = fastSessions.remove(m.groupValues[1]) ?: return
        val addr = InetSocketAddress(m.groupValues[2], m.groupValues[3].toInt())
        for (name in listOf("beginCheckCam", "onConnected")) P2PSession::class.java.getDeclaredMethod(name, InetSocketAddress::class.java).apply { isAccessible = true }.invoke(s, addr)
    }

    private class Ctx(store: SessionStore, quiet: Boolean = false) : AutoCloseable {
        val b = DirectBackend(store, log = { if (FAST) fastHook(it); if (!quiet && !it.contains("<<<")) out(it) })
        init { runBlocking { b.devices() }; if (FAST) P2PWire.CHECK_CAM[1] = 0x42 }
        fun fresh(a: Stations.StationAddr, label: String): P2PSession = b.stations.newSession(a, label).also { if (FAST) fastSessions[label] = it }.start()
        suspend fun addr(sn: String): Stations.StationAddr = b.stationAddr(sn).let { Stations.StationAddr(it.sn, it.p2pDid, it.lanIp, it.adminUserId, null) }
        suspend fun open(sn: String, label: String): P2PSession {
            val s = fresh(addr(sn), label)
            s.awaitConnected(8_000)
            s.awaitLevel2(8_000)
            return s
        }
        override fun close() = b.close()
    }

    /** A fingerprint of the session's level-2 key (to compare sessions; the key itself is never shown). */
    private fun keyPrint(s: P2PSession): String = try {
        val f = P2PSession::class.java.getDeclaredField("level2Key").apply { isAccessible = true }
        val k = f.get(s) as? ByteArray
        if (k == null) "none" else MessageDigest.getInstance("SHA-256").digest(k).hex(0, 3)
    } catch (e: Exception) { "?" }

    private class Seen(val at: Long, val cmd: Int, val ch: Int, val dt: Int, val size: Int, val sign: Int, val key: Boolean, val w: Int, val h: Int, val stamp: Long, val codec: Int)

    /** Records every frame of a session (time, command, channel, size; video header fields). */
    private class Tap(val s: P2PSession, val keepJson: Boolean = false) : AutoCloseable {
        val seen = ConcurrentLinkedQueue<Seen>()
        val jsons = ConcurrentLinkedQueue<Pair<Long, String>>()
        private val l: (P2PFrame) -> Unit = { f ->
            val r = f.raw
            val v = f.commandId == Cmd.VIDEO_FRAME && r.size >= 22
            seen += Seen(ms(), f.commandId, f.channel, f.dataType, r.size, f.signCode, v && VideoHeader.keyframe(r), if (v) VideoHeader.width(r) else 0, if (v) VideoHeader.height(r) else 0, if (v) VideoHeader.stamp48(r) else 0, if (r.size > 5) r.u8(5) else -1)
            if (keepJson && f.json != null) jsons += ms() to f.json.toString()
            else if (keepJson && f.commandId != Cmd.VIDEO_FRAME && f.commandId != Cmd.AUDIO_FRAME) jsons += ms() to "cmd ${f.commandId} ch${f.channel} dt${f.dataType} sign${f.signCode} ${f.data.size} B code=${if (f.data.size >= 4) f.data.i32le(0) else null}"
        }
        init { s.frameListeners += l }
        fun video(ch: Int, since: Long = 0) = seen.filter { it.cmd == Cmd.VIDEO_FRAME && it.ch == ch && it.at >= since }
        fun audio(ch: Int, since: Long = 0) = seen.filter { it.cmd == Cmd.AUDIO_FRAME && it.ch == ch && it.at >= since }
        override fun close() { s.frameListeners -= l }
    }

    private fun videoStats(v: List<Seen>, label: String, sentAt: Long) {
        if (v.isEmpty()) { out("$label: NO VIDEO"); return }
        val keys = v.filter { it.key }
        val span = (v.last().at - v.first().at).coerceAtLeast(1)
        val bytes = v.sumOf { it.size.toLong() }
        val sizes = v.groupingBy { "${it.w}x${it.h}" }.eachCount()
        val stampSpan = v.last().stamp - v.first().stamp
        val keyGaps = keys.zipWithNext { a, b -> b.stamp - a.stamp }
        out("$label: first frame +${v.first().at - sentAt} ms (key=${v.first().key}), first keyframe +${keys.firstOrNull()?.let { it.at - sentAt }} ms; ${v.size} frames (${keys.size} key) in $span ms = ${"%.1f".format((v.size - 1) * 1000.0 / span)} fps by arrival, ${if (stampSpan in 1..86_400_000) "%.1f".format((v.size - 1) * 1000.0 / stampSpan) else "-"} fps by stamp; ${bytes * 8 / span} kbit/s; sizes $sizes codec=${v.first().codec} sign=${v.groupingBy { it.sign }.eachCount()}; key sizes ${keys.take(6).map { it.size / 1024 }} KiB; key gaps ${keyGaps.take(8)} ms; max piece ${v.maxOf { it.size }}")
    }

    private fun liveStart(s: P2PSession, channel: Int, extra: Map<String, Any?> = emptyMap(), drop: Set<String> = emptySet()): Boolean {
        val ecc = Crypto.generateEc()
        val payload = linkedMapOf<String, Any?>(
            "ClientOS" to "IOS", "accountId" to s.adminUserId, "camera_type" to 0, "entrytype" to 0,
            "key" to ecc.publicUncompressed.hex(1, 64), "streamtype" to 2,
        )
        payload.putAll(extra)
        for (k in drop) payload.remove(k)
        return s.sendMediaPayloadLevel2(Cmd.START_REALTIME_MEDIA, channel, payload)
    }

    private fun liveStop(s: P2PSession, channel: Int) = s.sendMediaPayloadLevel2(Cmd.STOP_REALTIME_MEDIA, channel, emptyMap<String, Any>())

    private fun control(s: P2PSession, channel: Int, commandType: Int, data: Map<String, Any?>) =
        s.sendRawLevel2(jsonString(linkedMapOf("commandType" to commandType, "data" to data)), channel, Cmd.CONTROL_PAYLOAD)

    private suspend fun waitFor(timeoutMs: Long, stepMs: Long = 5, cond: () -> Boolean): Boolean {
        val end = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < end) { if (cond()) return true; delay(stepMs) }
        return cond()
    }

    fun run(args: List<String>, store: SessionStore) {
        when (args.firstOrNull()) {
            "rawlookup" -> rawLookup(store, args.getOrNull(1)?.toInt() ?: 5)
            "rawfast" -> rawFast(store, args.getOrNull(1) ?: "v0", args.getOrNull(2)?.toInt() ?: 3)
            "handshake" -> handshake(store, args.getOrNull(1)?.toInt() ?: 5)
            "sessions" -> sessions(store, args[1].toInt(), args.getOrNull(2)?.toLong() ?: 6000)
            "live-cold" -> liveCold(store, args[1], args.getOrNull(2)?.toInt() ?: 3)
            "live-warm" -> liveWarm(store, args[1], args.getOrNull(2)?.toInt() ?: 6, args.getOrNull(3)?.toLong() ?: 2500)
            "live-var" -> liveVar(store, args[1], args.getOrNull(2) ?: "{}", args.getOrNull(3)?.toLong() ?: 8000, args.getOrNull(4) ?: "")
            "live-multi" -> liveMulti(store, args[1].split(","), args.getOrNull(2) ?: "same", args.getOrNull(3)?.toLong() ?: 8000)
            "live-shared" -> liveShared(store, args[1], args[2])
            "images" -> images(store, args[1], args[2], args.getOrNull(3)?.toInt() ?: 8, args.getOrNull(4) ?: "abcd")
            "evlist" -> evlist(store, args[1], args.drop(2))
            "clip" -> clip(store, args[1], args[2], args.getOrNull(3) ?: "full")
            "evstream" -> evstream(store, args[1], args[2], args.getOrNull(3)?.toInt() ?: 1, args.getOrNull(4)?.toLong() ?: 6000, args.getOrNull(5) ?: "station")
            "c247" -> c247(store, args[1], args[2].split(",").map { it.toLong() }, args.getOrNull(3)?.toInt() ?: 2, args.getOrNull(4)?.toLong() ?: 1500)
            "evraw" -> evraw(store, args[1], args[2], args.getOrNull(3)?.toInt() ?: 0, args.getOrNull(4)?.toInt() ?: 0)
            "ranges" -> Ctx(store, quiet = true).use { c -> runBlocking {
                val sn = args[1]; val now = System.currentTimeMillis() / 1000
                c.b.controlSession(sn)
                for (span in listOf(3600L, 3600L, 86400L, 604800L, 600L)) { val t = ms(); val r = c.b.continuousRanges(sn, now - span, now); out("ranges over ${span} s on a warm session: ${r.size} ranges in ${ms() - t} ms; last ends ${now - (r.lastOrNull()?.endSec ?: 0)} s ago") }
                val t = ms(); val st = c.b.storageInfo(sn, true); out("storage info: ${ms() - t} ms, ${st.disks.size} disks")
                val t2 = ms(); val pp = c.b.people(sn); out("people: ${ms() - t2} ms, ${pp.size} names")
                val t3 = ms(); val lp = c.b.latestPicture(sn); out("latest picture (summary + image): ${ms() - t3} ms, ${lp?.jpeg?.size} B")
                args.getOrNull(2)?.let { other -> val t4 = ms(); c.b.latestPicture(other); out("latest picture of another camera (summary cached): ${ms() - t4} ms") }
            } }
            "live-l1" -> liveL1(store, args[1], args.getOrNull(2)?.toInt() ?: 3)
            "upload-preview" -> uploadPreview(store, args[1], args.getOrNull(2))
            "v-clips" -> vClips(store, args[1], args.drop(2))
            "v-cancel" -> vCancel(store, args[1], args[2], args.getOrNull(3)?.toLong() ?: 500)
            "v-events" -> vEvents(store, args[1], args.drop(2))
            "v-cipher" -> vCipher(store)
            "pick" -> pick(store, args[1], args[2])
            "p2" -> Probes2.run(args.drop(1), store)
            "devices" -> DevicesProbe.run(args.drop(1), store)
            else -> println("research: rawlookup|handshake|sessions|live-cold|live-warm|live-var|live-multi|live-shared|images|evlist|clip|evstream|c247|pick")
        }
    }

    // ---------------------------------------------------------------------------------------------

    /** The LAN handshake by hand, step by step: broadcast-only lookup; lookup → CHECK_CAM → CAM_ID; CHECK_CAM alone. */
    private fun rawLookup(store: SessionStore, n: Int) = Ctx(store, quiet = true).use { c ->
        val hb = runBlocking { c.b.devices() }.first { it.kind == dev.eufyfix.core.api.DeviceKind.HOMEBASE }
        val a = runBlocking { c.addr(hb.sn) }
        val ip = a.lanIp ?: error("no LAN address")
        val lookup = P2PWire.frameMessage(P2PWire.LOCAL_LOOKUP, byteArrayOf(0, 0))
        val check = P2PWire.frameMessage(P2PWire.CHECK_CAM, P2PWire.checkCamPayload(a.p2pDid))
        val end = P2PWire.frameMessage(P2PWire.END)
        val did = P2PWire.p2pDidToBuffer(a.p2pDid)
        fun sock() = DatagramSocket(null as java.net.SocketAddress?).apply { bind(InetSocketAddress(0)); broadcast = true; soTimeout = 5 }
        fun recv(s: DatagramSocket, untilNs: Long, on: (DatagramPacket, ByteArray) -> Boolean) {
            val buf = ByteArray(2048)
            while (System.nanoTime() < untilNs) {
                val p = DatagramPacket(buf, buf.size)
                try { s.receive(p) } catch (_: SocketTimeoutException) { continue }
                if (on(p, buf.copyOf(p.length))) return
            }
        }
        // 1. Broadcast only (no unicast): does the HomeBase answer a lookup that names nobody?
        for (target in listOf("255.255.255.255", ip.substringBeforeLast('.') + ".255")) sock().use { s ->
            val t = System.nanoTime()
            s.send(DatagramPacket(lookup, lookup.size, InetSocketAddress(target, 32108)))
            var got = 0
            recv(s, t + 1_500_000_000L) { p, d ->
                got++
                val hasDid = d.size >= 24 && d.copyOfRange(4, 24).contentEquals(did)
                out("broadcast $target: answer from ${p.address.hostAddress}:${p.port} type=${"%02x".format(d.u8(1))} len=${d.size} after ${(System.nanoTime() - t) / 1_000_000.0} ms; carries this station's P2P id: $hasDid")
                false
            }
            if (got == 0) out("broadcast $target: no answer in 1.5 s")
        }
        // 2. Unicast lookup → CHECK_CAM → CAM_ID, timed, n times.
        repeat(n) { i ->
            sock().use { s ->
                val t = System.nanoTime()
                s.send(DatagramPacket(lookup, lookup.size, InetSocketAddress(ip, 32108)))
                var respAt = 0L; var camAt = 0L; var port = 0
                recv(s, t + 2_000_000_000L) { p, d ->
                    when (d.u8(1)) {
                        P2PWire.R_LOCAL_LOOKUP_RESP -> if (respAt == 0L) { respAt = System.nanoTime(); port = p.port; s.send(DatagramPacket(check, check.size, InetSocketAddress(p.address, p.port))) }
                        P2PWire.R_CAM_ID -> { camAt = System.nanoTime(); return@recv true }
                    }
                    false
                }
                out("lookup #$i: LOOKUP→RESP ${"%.1f".format((respAt - t) / 1e6)} ms (session port $port), CHECK_CAM→CAM_ID ${if (camAt > 0) "%.1f".format((camAt - respAt) / 1e6) else "none"} ms")
                if (camAt > 0) s.send(DatagramPacket(end, end.size, InetSocketAddress(ip, port)))
            }
            Thread.sleep(400)
        }
        // 3. CHECK_CAM straight at 32108 (no lookup): does it connect?
        sock().use { s ->
            val t = System.nanoTime()
            s.send(DatagramPacket(check, check.size, InetSocketAddress(ip, 32108)))
            var any = false
            recv(s, t + 1_200_000_000L) { p, d ->
                any = true
                out("CHECK_CAM without lookup: answer type=${"%02x".format(d.u8(1))} from port ${p.port} after ${"%.1f".format((System.nanoTime() - t) / 1e6)} ms")
                if (d.u8(1) == P2PWire.R_CAM_ID) { s.send(DatagramPacket(end, end.size, InetSocketAddress(p.address, p.port))); true } else false
            }
            if (!any) out("CHECK_CAM without lookup: no answer in 1.2 s")
        }
        // 4. Lookup and CHECK_CAM together to 32108 (pipelined), CHECK_CAM again on RESP.
        sock().use { s ->
            val t = System.nanoTime()
            s.send(DatagramPacket(lookup, lookup.size, InetSocketAddress(ip, 32108)))
            s.send(DatagramPacket(check, check.size, InetSocketAddress(ip, 32108)))
            recv(s, t + 1_500_000_000L) { p, d ->
                out("pipelined: type=${"%02x".format(d.u8(1))} from port ${p.port} after ${"%.1f".format((System.nanoTime() - t) / 1e6)} ms")
                if (d.u8(1) == P2PWire.R_LOCAL_LOOKUP_RESP) s.send(DatagramPacket(check, check.size, InetSocketAddress(p.address, p.port)))
                if (d.u8(1) == P2PWire.R_CAM_ID) { s.send(DatagramPacket(end, end.size, InetSocketAddress(p.address, p.port))); true } else false
            }
        }
    }

    /**
     * Can the 270 ms between CHECK_CAM and CAM_ID be skipped? Variants (all just the session handshake + one
     * GATEWAYINFO read): v0 wait for CAM_ID then ask; v1 ask right after CHECK_CAM; v2 send P2P_RDY (0x42) instead of
     * waiting, then ask; v3 answer the station's first 0x43 with 0x42, then ask; v4 echo its 0x43.
     */
    private fun rawFast(store: SessionStore, variant: String, n: Int) = Ctx(store, quiet = true).use { c ->
        val hb = runBlocking { c.b.devices() }.first { it.kind == dev.eufyfix.core.api.DeviceKind.HOMEBASE }
        val a = runBlocking { c.addr(hb.sn) }
        val ip = a.lanIp ?: error("no LAN address")
        val lookup = P2PWire.frameMessage(P2PWire.LOCAL_LOOKUP, byteArrayOf(0, 0))
        val check = P2PWire.frameMessage(P2PWire.CHECK_CAM, P2PWire.checkCamPayload(a.p2pDid))
        val rdy = P2PWire.frameMessage(byteArrayOf(0xF1.toByte(), 0x42), P2PWire.checkCamPayload(a.p2pDid))
        val end = P2PWire.frameMessage(P2PWire.END)
        val gw = P2PWire.frameMessage(P2PWire.DATA, P2PWire.commandHeader(0, Cmd.GATEWAYINFO) + P2PWire.voidCommandPayload(255))
        repeat(n) { i ->
            DatagramSocket(null as java.net.SocketAddress?).apply { bind(InetSocketAddress(0)); soTimeout = 2 }.use { s ->
                val t = System.nanoTime()
                fun at() = "%.1f".format((System.nanoTime() - t) / 1e6)
                s.send(DatagramPacket(lookup, lookup.size, InetSocketAddress(ip, 32108)))
                var peer: InetSocketAddress? = null
                var n43 = 0; var first43 = ""; var camId = ""; var ack = ""; var data = ""; var asked = false; var lastAsk = 0L; var len43 = 0; var did43 = false
                val buf = ByteArray(4096)
                val didBuf = P2PWire.p2pDidToBuffer(a.p2pDid)
                fun ask() { peer?.let { s.send(DatagramPacket(gw, gw.size, it)); asked = true; lastAsk = System.nanoTime() } }
                while (System.nanoTime() - t < (if (variant.endsWith("w")) 900_000_000L else 1_500_000_000L) && (data.isEmpty() || variant.endsWith("w"))) {
                    if (asked && ack.isEmpty() && System.nanoTime() - lastAsk > 20_000_000L) ask()
                    val p = DatagramPacket(buf, buf.size)
                    try { s.receive(p) } catch (_: SocketTimeoutException) { continue }
                    when (buf.u8(1)) {
                        P2PWire.R_LOCAL_LOOKUP_RESP -> if (peer == null) {
                            peer = InetSocketAddress(p.address, p.port)
                            when (variant) {
                                "v0", "v3", "v4" -> s.send(DatagramPacket(check, check.size, peer))
                                "v1" -> { s.send(DatagramPacket(check, check.size, peer)); ask() }
                                "v2", "v2w" -> { s.send(DatagramPacket(rdy, rdy.size, peer)); ask() }
                                "v5" -> { s.send(DatagramPacket(check, check.size, peer)); s.send(DatagramPacket(rdy, rdy.size, peer)); ask() }
                            }
                        }
                        0x43 -> {
                            n43++
                            if (n43 == 1) {
                                first43 = at(); len43 = p.length; did43 = p.length >= 24 && buf.copyOfRange(4, 24).contentEquals(didBuf)
                                when (variant) {
                                    "v3" -> { s.send(DatagramPacket(rdy, rdy.size, peer)); ask() }
                                    "v4" -> { s.send(DatagramPacket(buf.copyOf(p.length), p.length, peer)); ask() }
                                }
                            }
                        }
                        P2PWire.R_CAM_ID -> if (camId.isEmpty()) { camId = at(); if (!asked) ask() }
                        P2PWire.R_ACK -> if (ack.isEmpty()) ack = at()
                        P2PWire.R_DATA -> if (data.isEmpty()) {
                            data = at()
                            // ACK it so the station does not keep resending.
                            val ackMsg = P2PWire.frameMessage(P2PWire.ACK, P2PWire.ackPayload(buf.u8(5), buf.u16be(6)))
                            peer?.let { s.send(DatagramPacket(ackMsg, ackMsg.size, it)) }
                        }
                    }
                }
                out("rawfast $variant #$i: first 0x43 at $first43 ms (len $len43, carries id $did43), ${n43}x 0x43, CAM_ID at $camId ms, our GATEWAYINFO acked at $ack ms, answered at $data ms")
                peer?.let { s.send(DatagramPacket(end, end.size, it)) }
            }
            Thread.sleep(500)
        }
    }

    private fun handshake(store: SessionStore, n: Int) = Ctx(store).use { c ->
        runBlocking {
            val hb = c.b.devices().first { it.kind == dev.eufyfix.core.api.DeviceKind.HOMEBASE }
            val prints = ArrayList<String>()
            repeat(n) { i ->
                val t = ms()
                val s = c.fresh(c.addr(hb.sn), "hs$i")
                s.awaitConnected(8_000); val tc = ms()
                s.awaitLevel2(8_000); val tk = ms()
                prints += keyPrint(s)
                out("handshake #$i: connected +${tc - t} ms, level-2 +${tk - t} ms, peer port ${s.peer?.port}, key print ${prints.last()}")
                delay(600)
                out("  rtt ${s.rttMs} ms")
                s.close("research done")
                delay(500)
            }
            out("level-2 key prints across sessions: ${prints.distinct().size} distinct of ${prints.size}")
        }
    }

    private fun sessions(store: SessionStore, n: Int, holdMs: Long) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val hb = c.b.devices().first { it.kind == dev.eufyfix.core.api.DeviceKind.HOMEBASE }
            val list = ArrayList<P2PSession>()
            for (i in 0 until n) {
                val t = ms()
                val s = c.fresh(c.addr(hb.sn), "s$i")
                val ok = try { s.awaitConnected(6_000); true } catch (e: Exception) { false }
                val l2 = if (ok) s.awaitLevel2(6_000) else false
                out("session $i: connected=$ok level2=$l2 in ${ms() - t} ms port ${s.peer?.port}; earlier ones alive: ${list.count { !it.isClosed && it.isConnected }}/${list.size}")
                list += s
            }
            delay(holdMs)
            out("after ${holdMs} ms: alive ${list.count { !it.isClosed && it.pathAnswering }}/${list.size}; rtt ${list.map { it.rttMs }}; closed reasons ${list.mapNotNull { it.closeReason }.distinct()}")
            // Does each still answer a command? (storage-free check: the range query needs a camera; use GATEWAYINFO.)
            for ((i, s) in list.withIndex()) {
                if (s.isClosed) continue
                val tap = Tap(s)
                val t = ms()
                s.sendCommand(Cmd.GATEWAYINFO)
                val ok = waitFor(1500) { tap.seen.any { it.cmd == Cmd.GATEWAYINFO } }
                out("  session $i answers GATEWAYINFO: $ok after ${ms() - t} ms")
                tap.close()
            }
            for (s in list) s.close("research done")
            delay(400)
        }
    }

    private fun liveCold(store: SessionStore, sn: String, n: Int) = Ctx(store).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            repeat(n) { i ->
                val t = ms()
                val s = c.fresh(c.addr(sn), "cold$i")
                s.awaitConnected(8_000); val tc = ms()
                s.awaitLevel2(8_000); val tk = ms()
                val tap = Tap(s)
                liveStart(s, ch); val ts = ms()
                waitFor(12_000) { tap.video(ch).any { it.key } }
                val v = tap.video(ch)
                out("live-cold #$i: connect +${tc - t}, level-2 +${tk - t}, start sent +${ts - t}, first frame +${v.firstOrNull()?.let { it.at - t }}, first keyframe +${v.firstOrNull { it.key }?.let { it.at - t }} ms (start→keyframe ${v.firstOrNull { it.key }?.let { it.at - ts }} ms; frames before it: ${v.takeWhile { !it.key }.size})")
                delay(1500)
                videoStats(tap.video(ch), "  stream", ts)
                liveStop(s, ch); delay(400); tap.close(); s.close("research done"); delay(2500)
            }
        }
    }

    /** One held session: start → first keyframe → stop, n times, with a varying pause (is the keyframe made on demand?). */
    private fun liveWarm(store: SessionStore, sn: String, n: Int, gapMs: Long) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            val s = c.open(sn, "warm")
            val tap = Tap(s, keepJson = true)
            val waits = ArrayList<Long>()
            repeat(n) { i ->
                val ts = ms()
                liveStart(s, ch)
                waitFor(12_000) { tap.video(ch, ts).any { it.key } }
                val v = tap.video(ch, ts)
                val k = v.firstOrNull { it.key }
                waits += (k?.at ?: (ts + 99999)) - ts
                out("live-warm #$i: start→first frame ${v.firstOrNull()?.let { it.at - ts }} ms, →first keyframe ${k?.let { it.at - ts }} ms (${k?.size?.div(1024)} KiB ${k?.w}x${k?.h}); non-key before it: ${v.takeWhile { !it.key }.size}; stamp age of keyframe ${k?.let { System.currentTimeMillis() - it.stamp }} ms")
                delay(1200)
                liveStop(s, ch)
                waitFor(3000, 20) { tap.video(ch).lastOrNull()?.let { ms() - it.at > 400 } ?: true }
                delay(gapMs + (i * 137L) % 900)
            }
            out("start→keyframe: ${waits.sorted()} ms; answers seen: ${tap.jsons.map { it.second.take(100) }.distinct().take(6)}")
            tap.close(); s.close("research done"); delay(300)
        }
    }

    private fun parseExtra(json: String): Map<String, Any?> {
        val e = parseJsonOrNull(json) as? kotlinx.serialization.json.JsonObject ?: return emptyMap()
        return e.mapValues { it.value }
    }

    private fun liveVar(store: SessionStore, sn: String, extraJson: String, runMs: Long, drop: String) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            val s = c.open(sn, "var")
            val tap = Tap(s, keepJson = true)
            val ts = ms()
            liveStart(s, ch, parseExtra(extraJson), drop.split(",").filter { it.isNotBlank() }.toSet())
            delay(runMs)
            videoStats(tap.video(ch), "live-var $extraJson drop=[$drop]", ts)
            val a = tap.audio(ch)
            out("  audio ${a.size} frames, codec byte ${a.firstOrNull()?.codec}; other channels with media: ${tap.seen.filter { it.cmd == Cmd.VIDEO_FRAME && it.ch != ch }.groupingBy { it.ch }.eachCount()}")
            out("  answers: ${tap.jsons.map { it.second.take(110) }.distinct().filter { !it.contains("db_bypass") }.take(6)}")
            liveStop(s, ch); delay(500); tap.close(); s.close("research done"); delay(300)
        }
    }

    /** Several cameras at once: on one session ("same") or one session each ("sep"). */
    private fun liveMulti(store: SessionStore, sns: List<String>, mode: String, runMs: Long) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val chans = sns.map { c.b.cameraChannel(it) }
            val sessions = if (mode == "same") c.open(sns[0], "multi").let { s -> sns.map { s } } else sns.mapIndexed { i, sn -> c.open(sn, "multi$i") }
            val taps = sessions.distinct().associateWith { Tap(it) }
            val ts = ms()
            for ((i, ch) in chans.withIndex()) liveStart(sessions[i], ch)
            delay(runMs)
            for ((i, ch) in chans.withIndex()) videoStats(taps.getValue(sessions[i]).video(ch), "live-multi[$mode] ${sns[i].takeLast(4)} ch$ch", ts)
            for ((i, ch) in chans.withIndex()) liveStop(sessions[i], ch)
            delay(500)
            for (s in sessions.distinct()) s.close("research done")
            delay(300)
        }
    }

    /** Live and database work on ONE session: does a day read / picture still answer while video flows? */
    private fun liveShared(store: SessionStore, sn: String, day: String) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            val s = c.open(sn, "shared")
            val tap = Tap(s)
            val ts = ms()
            liveStart(s, ch)
            waitFor(8000) { tap.video(ch).any { it.key } }
            out("live flowing after ${ms() - ts} ms; now a day read on the same session")
            val t1 = ms()
            val rows = try { s.readDatabase("history_record_info", StationDb.ALBUM_QUERY, dayQuery(day, 250), 20_000) } catch (e: Exception) { out("day read failed: ${e.message}"); emptyList() }
            out("day read on the live session: ${rows.size} groups in ${ms() - t1} ms")
            val t2 = ms()
            val before = tap.video(ch).size
            delay(2000)
            out("video kept flowing: ${tap.video(ch).size - before} frames in ${ms() - t2} ms")
            videoStats(tap.video(ch), "live-shared", ts)
            liveStop(s, ch); delay(400); tap.close(); s.close("research done"); delay(300)
        }
    }

    private fun dayQuery(day: String, count: Int, endDay: String = day) = linkedMapOf<String, Any?>(
        "count" to count, "start_date" to day, "end_date" to endDay, "start_id" to 0, "end_id" to 1, "flag" to 0,
        "need_ai" to 1, "res_unzip" to 1, "update_time" to "0", "start_time" to "0", "alarm_id" to "",
    )

    private suspend fun snapshotPaths(c: Ctx, sn: String, day: String, n: Int): List<String> {
        val (rows, _) = c.b.db.stationDay(sn, StationDb.normalizeDay(day))
        return rows.mapNotNull { it["storage_path"].str }.filter { StationDb.PATH_RE.matches(it) }.map { it.substringBeforeLast('/') + "/snapshort.jpg" }.distinct().take(n)
    }

    private fun imageRequest(s: P2PSession, files: List<String>, tag: String) =
        s.sendDatabase(jsonString(linkedMapOf("account_id" to s.adminUserId, "cmd" to Cmd.DATABASE_IMAGE, "mChannel" to 0, "payload" to files.map { mapOf("file" to it) }, "transaction" to tag)), 0)

    /** Event pictures: one at a time, several in one request, several requests at once, and over two sessions. */
    private fun images(store: SessionStore, sn: String, day: String, n: Int, order: String) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val files = snapshotPaths(c, sn, day, n * 4)
            out("${files.size} snapshot paths for $day")
            if (files.size < n * 4) out("  (fewer than ${n * 4}: results reuse some)")
            fun part(i: Int) = files.drop(i * n).take(n).ifEmpty { files.take(n) }
            val s = c.b.controlSession(sn)
            class Got(val at: Long, val file: String, val bytes: Int)
            val got = ConcurrentLinkedQueue<Got>()
            val l: (P2PFrame) -> Unit = { f ->
                if (f.commandId == Cmd.DATABASE_IMAGE) {
                    val j = f.json
                    val content = j["content"].str
                    if (content != null) got += Got(ms(), j["file"].str ?: "", content.length * 3 / 4)
                    else out("  1308 frame without content: ${f.data.size} B json=${j?.toString()?.take(120)}")
                }
            }
            s.frameListeners += l
            suspend fun step_a(k: Int) {
                val a = part(k); val t = ms(); val per = ArrayList<Long>()
                for (f in a) { val t1 = ms(); val n0 = got.size; imageRequest(s, listOf(f), f); waitFor(6000, 2) { got.size > n0 }; per += ms() - t1 }
                out("a) sequential: ${a.size} pictures in ${ms() - t} ms; each ${per} ms; sizes ${got.map { it.bytes / 1024 }} KiB")
            }
            suspend fun step_b(k: Int) {
                val a = part(k); val t = ms()
                imageRequest(s, a, "batch")
                waitFor(8000, 2) { got.size >= a.size }
                delay(300)
                out("b) one request for ${a.size} files: ${got.size} answers; arrival ${got.map { it.at - t }} ms; distinct files answered ${got.map { it.file }.distinct().size}; all asked-for: ${got.map { it.file }.toSet() == a.toSet()}")
            }
            suspend fun step_c(k: Int) {
                val a = part(k); val t = ms()
                for (f in a) imageRequest(s, listOf(f), f)
                waitFor(8000, 2) { got.size >= a.size }
                delay(300)
                out("c) ${a.size} requests at once on one session: ${got.size} answers; arrival ${got.map { it.at - t }} ms; in order: ${got.map { it.file } == a}; distinct ${got.map { it.file }.distinct().size}")
            }
            suspend fun step_d(k: Int) {
                val a = part(k); val t = ms()
                val s2 = c.open(sn, "img2")
                val t2 = ms()
                s2.frameListeners += l
                a.forEachIndexed { i, f -> imageRequest(if (i % 2 == 0) s else s2, listOf(f), f) }
                waitFor(8000, 2) { got.size >= a.size }
                delay(300)
                out("d) ${a.size} requests over two sessions (second took ${t2 - t} ms to open): ${got.size} answers; arrival since sending ${got.map { it.at - t2 }} ms")
                s2.close("research done")
            }
            order.forEachIndexed { k, ch -> when (ch) { 'a' -> step_a(k); 'b' -> step_b(k); 'c' -> step_c(k); 'd' -> step_d(k) }; delay(600); got.clear() }
            s.frameListeners -= l
            // e) the same picture twice (is there a station-side cache effect?)
            run {
                val f = files.last()
                val t1 = ms(); s.requestImage(f); val d1 = ms() - t1
                val t2 = ms(); s.requestImage(f); val d2 = ms() - t2
                out("e) same file twice: $d1 ms then $d2 ms")
            }
        }
    }

    /** The day read: time to first chunk and to the end, size, for several `count`s / date spans; two days on two sessions. */
    private fun evlist(store: SessionStore, sn: String, specs: List<String>) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val s = c.b.controlSession(sn)
            val a = c.addr(sn)
            val l1 = P2PWire.level1Key(a.sn, a.p2pDid)
            class Chunk(val at: Long, val size: Int)
            val chunks = ConcurrentLinkedQueue<Chunk>()
            var head: String? = null
            fun listener(tag: String): (P2PFrame) -> Unit = { f ->
                if (f.commandId == Cmd.DATABASE) {
                    chunks += Chunk(ms(), f.raw.size)
                    if (head == null) {
                        val n = f.raw.size - f.raw.size % 16
                        val txt = if (f.data.isNotEmpty() && f.data[0] == '{'.code.toByte()) String(f.data, Charsets.UTF_8) else try { String(Crypto.aesEcb(false, l1, f.raw, 0, n), Charsets.UTF_8) } catch (_: Exception) { "" }
                        head = txt.take(260)
                    }
                }
            }
            val l = listener("a")
            s.frameListeners += l
            // spec: day[:count[:endDay]]  or  inner=<n>:day  (other read-only album queries are not tried here)
            for (spec in specs) {
                if (spec.startsWith("par=")) continue
                val p = spec.split(":")
                val day = p[0]; val count = p.getOrNull(1)?.toInt() ?: 250; val endDay = p.getOrNull(2) ?: day
                chunks.clear(); head = null
                val t = ms()
                val groups = try { s.readDatabase("history_record_info", StationDb.ALBUM_QUERY, dayQuery(day, count, endDay), 30_000) } catch (e: Exception) { out("read $spec failed: ${e.message}"); null }
                val done = ms()
                val rows = groups?.firstOrNull { it["table_name"].str == "history_record_info" }?.get("payload") as? kotlinx.serialization.json.JsonArray
                val crops = groups?.firstOrNull { it["table_name"].str == "record_crop_picture_info" }?.get("payload") as? kotlinx.serialization.json.JsonArray
                val days = rows?.mapNotNull { it["start_time"].str?.take(10) }?.groupingBy { it }?.eachCount()
                out("evlist $spec: ${rows?.size} rows + ${crops?.size} crops in ${done - t} ms; first chunk +${chunks.firstOrNull()?.let { it.at - t }} ms, last +${chunks.lastOrNull()?.let { it.at - t }} ms, ${chunks.size} chunks, ${chunks.sumOf { it.size } / 1024} KiB; tables ${groups?.map { it["table_name"].str }}; rows per day $days")
                if (spec == specs.first()) {
                    out("  answer starts: ${head?.replace(Regex("\"(account_id|user_id|admin_user_id)\":\"[^\"]*\""), "\"$1\":\"***\"")}")
                    out("  row keys: ${(rows?.firstOrNull() as? kotlinx.serialization.json.JsonObject)?.keys}")
                }
                delay(400)
            }
            s.frameListeners -= l
            specs.firstOrNull { it.startsWith("par=") }?.let { par ->
                val days = par.removePrefix("par=").split("+")
                suspend fun read(x: P2PSession, d: String, need: Int = 1, unzip: Int = 1): String {
                    val t3 = ms(); val b0 = x.rxBytes
                    return try {
                        val g = x.readDatabase("history_record_info", StationDb.ALBUM_QUERY, dayQuery(d, 250).also { it["need_ai"] = need; it["res_unzip"] = unzip }, 8_000)
                        "$d on ${x.label}: ${(g.firstOrNull { it["table_name"].str == "history_record_info" }?.get("payload") as? kotlinx.serialization.json.JsonArray)?.size} rows, ${g.map { it["table_name"].str + "=" + ((it["payload"] as? kotlinx.serialization.json.JsonArray)?.size) }}, ${ms() - t3} ms, ${(x.rxBytes - b0) / 1024} KiB"
                    } catch (e: Exception) { "$d on ${x.label}: FAILED after ${ms() - t3} ms (${e.message}), ${(x.rxBytes - b0) / 1024} KiB arrived on it" }
                }
                val t = ms()
                for (d in days) out("  seq " + read(s, d))
                val seq = ms() - t
                out("  need_ai=0: " + read(s, days[0], 0))
                out("  need_ai=0 again: " + read(s, days[0], 0))
                out("  res_unzip=0: " + read(s, days[0], 1, 0))
                out("  need_ai=0 res_unzip=0: " + read(s, days[0], 0, 0))
                val s2 = c.open(sn, "db2")
                out("  alone on a second session: " + read(s2, days[0]))
                delay(1800)
                val t2 = ms()
                val res = coroutineScope { listOf(async { read(s, days[0]) }, async { read(s2, days.getOrElse(1) { days[0] }) }).awaitAll() }
                out("evlist: ${days.size} days sequential on one session $seq ms; two at once on two sessions ${ms() - t2} ms: $res")
                s2.close("research done")
            }
        }
    }

    /** The raw answer to a day read with the given need_ai / res_unzip (what does a "zipped" answer look like?). */
    private fun evraw(store: SessionStore, sn: String, day: String, needAi: Int, unzip: Int) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val s = c.b.controlSession(sn)
            val a = c.addr(sn)
            val l1 = P2PWire.level1Key(a.sn, a.p2pDid)
            val acc = java.io.ByteArrayOutputStream()
            val meta = ArrayList<String>()
            var lastAt = 0L
            val l: (P2PFrame) -> Unit = { f ->
                if (f.commandId == Cmd.DATABASE) {
                    val n = f.raw.size - f.raw.size % 16
                    val plain = if (f.signCode == 2 || f.signCode == 8) f.data else if (f.signCode > 0) Crypto.aesEcb(false, l1, f.raw, 0, n) else f.raw
                    synchronized(acc) { acc.write(plain); if (meta.size < 6) meta += "sign${f.signCode} raw ${f.raw.size} dt${f.dataType} ch${f.channel}" }
                    lastAt = ms()
                }
            }
            s.frameListeners += l
            val t = ms()
            s.sendDatabase(jsonString(linkedMapOf("account_id" to s.adminUserId, "cmd" to Cmd.DATABASE, "mChannel" to 255, "mValue3" to 0, "payload" to linkedMapOf("cmd" to StationDb.ALBUM_QUERY, "table" to "history_record_info", "payload" to dayQuery(day, 250).also { it["need_ai"] = needAi; it["res_unzip"] = unzip }, "transaction" to System.currentTimeMillis().toString()))), 255)
            waitFor(6000, 20) { lastAt != 0L && ms() - lastAt > 700 }
            s.frameListeners -= l
            val all = acc.toByteArray()
            out("evraw need_ai=$needAi res_unzip=$unzip: ${all.size} bytes in ${lastAt - t} ms; frames $meta")
            val text = String(all, Charsets.ISO_8859_1)
            fun show(x: String) = x.replace(Regex("[^ -~]"), ".").replace(Regex("\"account(_id)?\":\"[^\"]*\""), "\"account\":\"***\"")
            out("  magic ${all.hex(0, minOf(16, all.size))}")
            for (off in listOf(0, 4, 8, 12, 16)) if (all.size > off + 2) { val un = try { java.util.zip.GZIPInputStream(all.inputStream(off, all.size - off)).readBytes() } catch (_: Exception) { try { java.util.zip.InflaterInputStream(all.inputStream(off, all.size - off)).readBytes() } catch (_: Exception) { try { java.util.zip.InflaterInputStream(all.inputStream(off, all.size - off), java.util.zip.Inflater(true)).readBytes() } catch (_: Exception) { null } } }; if (un != null && un.size > 100) { out("  inflates from offset $off → ${un.size} bytes: ${show(String(un, Charsets.UTF_8).take(260))}"); break } }
            out("  head: ${show(text.take(300))}")
            out("  tail: ${show(text.takeLast(120))}")
            // Try the obvious containers.
            val j = parseJsonOrNull(String(all, Charsets.UTF_8).trimEnd(' '))
            out("  parses as JSON: ${j != null}; keys ${(j as? kotlinx.serialization.json.JsonObject)?.keys}; data is ${j?.get("data")?.let { it::class.simpleName }}")
            val dataStr = j["data"].str
            if (dataStr != null) {
                out("  data string: ${dataStr.length} chars, starts ${show(dataStr.take(60))}")
                val raw = try { java.util.Base64.getDecoder().decode(dataStr.trim()) } catch (e: Exception) { null }
                if (raw != null) {
                    out("  base64 → ${raw.size} bytes, magic ${raw.hex(0, minOf(8, raw.size))}")
                    val un = try { java.util.zip.GZIPInputStream(raw.inputStream()).readBytes() } catch (_: Exception) { try { java.util.zip.InflaterInputStream(raw.inputStream()).readBytes() } catch (_: Exception) { null } }
                    if (un != null) out("  inflated → ${un.size} bytes: ${show(String(un, Charsets.UTF_8).take(200))}")
                }
            }
        }
    }

    /** Does the HomeBase take a live start sealed at level 1 (no GATEWAYINFO round trip needed), sent the moment the session connects? */
    private fun liveL1(store: SessionStore, sn: String, n: Int) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            repeat(n) { i ->
                val t = ms()
                val s = c.fresh(c.addr(sn), "l1$i")
                s.awaitConnected(8_000); val tc = ms()
                val tap = Tap(s, keepJson = true)
                val ecc = Crypto.generateEc()
                val payload = linkedMapOf<String, Any?>("ClientOS" to "IOS", "accountId" to s.adminUserId, "camera_type" to 0, "entrytype" to 0, "key" to ecc.publicUncompressed.hex(1, 64), "streamtype" to 2)
                s.sendStringCommand(Cmd.SET_PAYLOAD, jsonString(linkedMapOf("account_id" to s.adminUserId, "cmd" to Cmd.START_REALTIME_MEDIA, "mChannel" to ch, "mValue3" to Cmd.START_REALTIME_MEDIA, "payload" to payload)), ch)
                val ts = ms()
                val ok = waitFor(3_500) { tap.video(ch).any { it.key } }
                val v = tap.video(ch)
                out("live-l1 #$i: connect +${tc - t}, level-1 start sent +${ts - t}, level-2 key by then: ${s.hasLevel2Key}; video: $ok, first keyframe +${v.firstOrNull { it.key }?.let { it.at - t }} ms (start→keyframe ${v.firstOrNull { it.key }?.let { it.at - ts }} ms) ${v.firstOrNull()?.let { "${it.w}x${it.h} sign ${it.sign}" }}; answers ${tap.jsons.map { it.second.take(60) }.filter { !it.contains("db_bypass") }.take(4)}")
                if (!ok) { s.awaitLevel2(3000); liveStart(s, ch); waitFor(4000) { tap.video(ch).any { it.key } }; out("   (level-2 start afterwards: video ${tap.video(ch).isNotEmpty()})") }
                delay(800)
                liveStop(s, ch); delay(400); tap.close(); s.close("research done"); delay(2500)
            }
        }
    }

    /**
     * Prints the cloud request a night vision change WOULD be followed by. Nothing is sent: no P2P write, no HTTP call
     * (the body is only built). Headers aren't shown: they are the session's signed ones, as for every cloud call.
     */
    private fun uploadPreview(store: SessionStore, sn: String, value: String?) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val i = c.b.info(sn)
            val current = i.device.props["nightVision"]
            val v: Any = value ?: current ?: 1
            val p = dev.eufyfix.core.direct.Control.cloudParam("nightVision", v, i.model, i.attached, i.raw["device_type"].int, i.params.keys)
            out("night vision of ${i.device.name} (${i.model}) is $current in the cloud record (raw param 1277 = ${i.params[1277]}); previewing a write of $v")
            if (p == null) { out("no cloud param for this write on this camera: nothing would be uploaded"); return@runBlocking }
            val r = c.b.cloud.paramUpload(sn, i.stationSn, listOf(p))
            out("WOULD SEND (not sent): POST https://${r.host}${r.path}")
            out("  body (before the usual encryption + signature): ${jsonString(r.body)}")
            out("  headers: the session's signed + authed set (x-auth-token, x-signature, …: not printed)")
        }
    }

    private class EndSink : dev.eufyfix.core.api.MediaSink {
        val t0 = ms()
        @Volatile var first = 0L
        @Volatile var last = 0L
        @Volatile var ended = 0L
        @Volatile var error: Throwable? = null
        val video = java.util.concurrent.atomic.AtomicInteger(0)
        val keys = java.util.concurrent.atomic.AtomicInteger(0)
        val audio = java.util.concurrent.atomic.AtomicInteger(0)
        @Volatile var firstStamp = 0L
        @Volatile var lastStamp = 0L
        val done = java.util.concurrent.CountDownLatch(1)
        override fun onVideo(codec: dev.eufyfix.core.api.VideoCodec, keyframe: Boolean, timestampMs: Long, width: Int, height: Int, data: ByteArray) {
            if (first == 0L) { first = ms(); firstStamp = timestampMs }
            last = ms(); lastStamp = timestampMs
            video.incrementAndGet(); if (keyframe) keys.incrementAndGet()
        }
        override fun onAudio(timestampMs: Long, data: ByteArray, codec: dev.eufyfix.core.api.AudioCodec) { audio.incrementAndGet() }
        override fun onFlush() {}
        override fun onEnd(error: Throwable?) { this.error = error; ended = ms(); done.countDown() }
        fun line() = "first frame +${if (first > 0) first - t0 else -1} ms, last frame +${if (last > 0) last - t0 else -1} ms, onEnd +${if (ended > 0) ended - t0 else -1} ms${error?.let { " ERROR ${it.message}" } ?: ""}; ${video.get()} video (${keys.get()} key), ${audio.get()} audio, footage ${lastStamp - firstStamp} ms"
    }

    /** Clips through the real backend, one right after the other (the second starts inside the first's late-finish window). */
    private fun vClips(store: SessionStore, sn: String, ids: List<String>) = Ctx(store).use { c ->
        runBlocking {
            c.b.controlSession(sn)
            c.b.events(sn, ids[0].take(8)) // the day's rows, so the timing below is the transfer alone
            for (id in ids) {
                val want = c.b.db.recordRow(sn, id)?.get("frame_num").int
                val sink = EndSink()
                val h = c.b.eventPlayback(sn, id, sink)
                sink.done.await(30, java.util.concurrent.TimeUnit.SECONDS)
                out("v-clips $id (row frame_num $want): ${sink.line()}")
                h.close()
            }
            delay(2800)
        }
    }

    /** Back out of a clip after `afterMs`, then play it in full at once: is the second one whole and clean? */
    private fun vCancel(store: SessionStore, sn: String, id: String, afterMs: Long) = Ctx(store).use { c ->
        runBlocking {
            c.b.controlSession(sn)
            c.b.events(sn, id.take(8))
            val want = c.b.db.recordRow(sn, id)?.get("frame_num").int
            val a = EndSink()
            val h = c.b.eventPlayback(sn, id, a)
            delay(afterMs)
            val tClose = ms()
            h.close()
            val b2 = EndSink()
            val h2 = c.b.eventPlayback(sn, id, b2)
            b2.done.await(30, java.util.concurrent.TimeUnit.SECONDS)
            out("v-cancel after $afterMs ms: the cancelled one got ${a.video.get()} video frames, its last +${if (a.last > 0) a.last - tClose else -1} ms after the close")
            out("  the next one (row frame_num $want), asked ${b2.t0 - tClose} ms after the close: ${b2.line()}; stamps in order from ${b2.firstStamp}")
            h2.close()
            delay(500)
        }
    }

    /** The day list through the real backend: time and bytes received for it. */
    private fun vEvents(store: SessionStore, sn: String, days: List<String>) = Ctx(store).use { c ->
        runBlocking {
            val s = c.b.controlSession(sn)
            for (d in days) {
                val b0 = s.rxBytes; val t = ms()
                val ev = c.b.events(sn, d, fresh = true)
                out("v-events $d: ${ev.size} events of this camera in ${ms() - t} ms, ${(s.rxBytes - b0) / 1024} KiB received; types ${ev.flatMap { it.types }.groupingBy { it }.eachCount()}")
            }
            // Two reads at once from two clients of the HomeBase (here: a second session): the loser must recover by its retry.
            val s2 = c.open(sn, "other")
            val t = ms()
            val both = coroutineScope {
                listOf(
                    async { val t1 = ms(); val n = c.b.events(sn, days[0], fresh = true).size; "backend: $n events in ${ms() - t1} ms" },
                    async { val t1 = ms(); try { s2.readDatabase("history_record_info", StationDb.ALBUM_QUERY, dayQuery(days.last(), 250), 4_000); "other client: answered in ${ms() - t1} ms" } catch (e: Exception) { "other client: no answer (${ms() - t1} ms)" } },
                ).awaitAll()
            }
            out("v-events collision: $both; total ${ms() - t} ms")
            s2.close("research done")
        }
    }

    /**
     * The kept cipher key: two backends in a row sharing one (in-memory) remote-keys store, then a third whose kept
     * key was swapped for a wrong one (it must notice and ask the cloud again). Keys are never printed.
     */
    private fun vCipher(store: SessionStore) {
        val keys = dev.eufyfix.core.direct.MemorySessionStore()
        fun once(label: String) {
            val lines = java.util.concurrent.ConcurrentLinkedQueue<String>()
            DirectBackend(store, log = { lines += it; if (it.contains("fit cipher")) out(it) }, remoteKeys = keys).use { b ->
                runBlocking {
                    val hb = b.devices().first { it.kind == dev.eufyfix.core.api.DeviceKind.HOMEBASE }
                    val t = ms()
                    val s = b.controlSession(hb.sn)
                    out("$label: control session with level-2=${s.hasLevel2Key} in ${ms() - t} ms; ${lines.firstOrNull { it.contains("level-2 key ready") }?.substringAfter("] ")}")
                }
            }
            val o = keys.load()?.let { parseJsonOrNull(it) }
            out("   store now holds: ${(o as? kotlinx.serialization.json.JsonObject)?.keys?.map { if (it.startsWith("T")) "dsk:" + it.takeLast(4) else it }} ciphers ${(o?.get("_ciphers") as? kotlinx.serialization.json.JsonObject)?.map { it.key + ":print " + MessageDigest.getInstance("SHA-256").digest((it.value["ecc"].str ?: "").toByteArray()).hex(0, 3) }}")
        }
        once("first run (nothing kept)")
        Thread.sleep(800)
        once("second run (key kept)")
        // Swap the kept ECC key for another valid-looking one: the session must fall back to the cloud's.
        val o = parseJsonOrNull(keys.load()!!) as kotlinx.serialization.json.JsonObject
        val wrong = Crypto.generateEc().privateKey.let { (it as java.security.interfaces.ECPrivateKey).s.toString(16).padStart(64, '0') }
        val ciphers = (o["_ciphers"] as kotlinx.serialization.json.JsonObject).mapValues { kotlinx.serialization.json.JsonObject(mapOf("ecc" to kotlinx.serialization.json.JsonPrimitive(wrong))) }
        keys.save(kotlinx.serialization.json.JsonObject(o + ("_ciphers" to kotlinx.serialization.json.JsonObject(ciphers))).toString())
        Thread.sleep(800)
        once("third run (kept key is wrong)")
    }

    /** List a day's recordings of a camera (id, start, seconds, path tail) to pick test clips. */
    private fun pick(store: SessionStore, sn: String, day: String) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val ev = c.b.events(sn, day)
            out("${ev.size} events on $day")
            for (e in ev.takeLast(12)) { val r = c.b.db.recordRow(sn, e.id); out("  ${e.id} ${e.start} ${e.endSec - e.startSec} s ${e.types} frame_num=${r?.get("frame_num").int} folder_size=${r?.get("folder_size").int} ${r?.get("res_best_width").int}x${r?.get("res_best_height").int} video_type=${r?.get("video_type").int}") }
        }
    }

    /** One recording by CMD_DOWNLOAD_VIDEO: first frame, throughput; `cancel` = try CMD_DOWNLOAD_CANCEL (1051) mid-way; `par:<id2>` = two at once on two sessions. */
    private fun clip(store: SessionStore, sn: String, id: String, mode: String) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            suspend fun pathOf(i: String) = c.b.db.recordRow(sn, i)?.get("storage_path").str ?: error("no such recording $i")
            suspend fun one(s: P2PSession, path: String, label: String, cancelAfterMs: Long? = null, cancelForm: String = "int") {
                val tap = Tap(s, keepJson = true)
                val d0 = s.rxDatagrams; val b0 = s.rxBytes
                val t = ms()
                s.sendStringPair(Cmd.DOWNLOAD_VIDEO, path, s.adminUserId, ch)
                var cancelledAt = 0L
                val end = System.currentTimeMillis() + 40_000
                while (System.currentTimeMillis() < end) {
                    if (tap.seen.any { it.cmd == Cmd.DOWNLOAD_FINISH }) break
                    if (cancelAfterMs != null && cancelledAt == 0L && tap.video(ch).isNotEmpty() && ms() - tap.video(ch).first().at >= cancelAfterMs) {
                        cancelledAt = ms()
                        when (cancelForm) {
                            "int" -> s.sendIntString(Cmd_DOWNLOAD_CANCEL, ch, 0, s.adminUserId, ch)
                            "void" -> s.sendCommand(Cmd_DOWNLOAD_CANCEL, ch)
                        }
                    }
                    if (cancelledAt != 0L && ms() - cancelledAt > 2500) break
                    delay(5)
                }
                val v = tap.video(ch); val a = tap.audio(ch)
                val fin = tap.seen.firstOrNull { it.cmd == Cmd.DOWNLOAD_FINISH }
                val lastMedia = (v + a).maxOfOrNull { it.at }
                val bytes = (v + a).sumOf { it.size.toLong() }
                val span = ((lastMedia ?: t) - (v.firstOrNull()?.at ?: t)).coerceAtLeast(1)
                val stampSpan = if (v.size > 1) v.last().stamp - v.first().stamp else 0
                out("$label: first frame +${v.firstOrNull()?.let { it.at - t }} ms, finish +${fin?.let { it.at - t }} ms; ${v.size} video (${v.count { it.key }} key) + ${a.size} audio, ${bytes / 1024} KiB, footage ${stampSpan} ms; ${bytes * 8 / span / 1000.0} Mbit/s over $span ms; ${s.rxDatagrams - d0} datagrams (${(s.rxBytes - b0) / maxOf(1, s.rxDatagrams - d0)} B avg), gaps skipped ${s.gapsSkipped}; ${v.firstOrNull()?.let { "${it.w}x${it.h} codec ${it.codec}" }}")
                if (cancelledAt != 0L) out("  cancel($cancelForm) sent +${cancelledAt - t} ms: last media +${lastMedia?.let { it - cancelledAt }} ms after it, frames after cancel+300ms: ${(v + a).count { it.at > cancelledAt + 300 }}, finish frame: ${fin != null}; non-media frames: ${tap.jsons.map { it.second }.takeLast(4)}")
                tap.close()
            }
            val s = c.b.controlSession(sn)
            when {
                mode == "full" -> { one(s, pathOf(id), "clip $id"); delay(300); one(s, pathOf(id), "clip $id again") }
                mode.startsWith("cancel") -> {
                    one(s, pathOf(id), "clip $id + cancel", cancelAfterMs = 150, cancelForm = mode.substringAfter(':', "int"))
                    delay(3000)
                    one(s, pathOf(id), "clip $id after the cancel (clean?)")
                }
                mode.startsWith("par:") -> {
                    val id2 = mode.removePrefix("par:")
                    val s2 = c.open(sn, "clip2")
                    val p1 = pathOf(id); val p2 = pathOf(id2)
                    coroutineScope { listOf(async { one(s, p1, "parallel A (session 1)") }, async { one(s2, p2, "parallel B (session 2)") }).awaitAll() }
                    s2.close("research done")
                }
                mode.startsWith("fresh") -> {
                    val s2 = c.open(sn, "clipfresh")
                    one(s2, pathOf(id), "clip on a second session")
                    s2.close("research done")
                }
            }
            delay(300)
        }
    }

    private const val Cmd_DOWNLOAD_CANCEL = 1051

    /**
     * An event recording as a STREAM, the way the eufy app opens one on a HomeBase 3 with firmware ≥ 4.2 (plugin
     * `openEventStream`): 1700 / 6001 `{cmd:0, play_type:1, play_speed, device_sn: <station>, record_id, key, file_path}`.
     */
    private fun evstream(store: SessionStore, sn: String, id: String, speed: Int, runMs: Long, snMode: String) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            val row = c.b.db.recordRow(sn, id) ?: error("no such recording")
            val path = row["storage_path"].str!!
            val station = c.b.info(sn).stationSn
            val s = c.b.controlSession(sn)
            val tap = Tap(s, keepJson = true)
            val t = ms()
            val idNum: Any = id.toLongOrNull() ?: id
            control(s, ch, 6001, linkedMapOf("cmd" to 0, "play_type" to 1, "play_speed" to speed, "device_sn" to (if (snMode == "station") station else sn), "record_id" to idNum, "key" to null, "file_path" to path))
            delay(runMs)
            val media = tap.seen.filter { it.cmd == Cmd.VIDEO_FRAME }
            out("evstream speed $speed ($snMode sn): video frames by channel ${media.groupingBy { it.ch }.eachCount()}; audio ${tap.seen.count { it.cmd == Cmd.AUDIO_FRAME }}")
            for (chan in media.map { it.ch }.distinct()) videoStats(tap.video(chan), "  ch$chan", t)
            val v = media
            if (v.size > 1) out("  footage delivered: ${v.last().stamp - v.first().stamp} ms in ${v.last().at - v.first().at} ms wall")
            out("  other frames: ${tap.jsons.map { "+${it.first - t} ${it.second.take(200)}" }.take(8)}")
            control(s, ch, 6001, linkedMapOf("cmd" to 1, "play_type" to 1, "play_speed" to 1, "device_sn" to (if (snMode == "station") station else sn), "record_id" to idNum, "key" to null, "file_path" to ""))
            delay(1200)
            out("  after stop: frames in the last 800 ms: ${tap.seen.count { it.cmd == Cmd.VIDEO_FRAME && it.at > ms() - 800 }}")
            tap.close()
        }
    }

    /** 24/7 start latency: for each begin time, play → first frame (what stamp, how far from the time asked), then stop. */
    private fun c247(store: SessionStore, sn: String, times: List<Long>, speed: Int, runMs: Long) = Ctx(store, quiet = true).use { c ->
        runBlocking {
            val ch = c.b.cameraChannel(sn)
            val s = c.b.controlSession(sn)
            val tap = Tap(s, keepJson = true)
            for (bt in times) {
                val t = ms()
                control(s, ch, 6001, linkedMapOf("play_type" to 0, "cmd" to 0, "begin_time" to bt, "device_sn" to sn, "file_path" to "", "play_speed" to speed, "session_id" to 125, "index" to 0, "sensor_id" to 0, "key" to null))
                waitFor(12_000) { tap.video(101, t).isNotEmpty() }
                val first = tap.video(101, t).firstOrNull()
                delay(runMs)
                val v = tap.video(101, t)
                val anyAt = tap.seen.firstOrNull { it.at >= t }?.let { it.at - t }
                out("24/7 begin ${bt} (${bt % 300} s into its 5-min file) speed $speed: first frame +${first?.let { it.at - t }} ms (first anything +$anyAt ms), stamp ${first?.let { it.stamp / 1000 - bt }} s after the time asked, key=${first?.key} ${first?.w}x${first?.h} ${first?.size?.div(1024)} KiB; ${v.size} frames (${v.count { it.key }} key), footage ${if (v.size > 1) v.last().stamp - v.first().stamp else 0} ms in ${if (v.size > 1) v.last().at - v.first().at else 0} ms, ${v.sumOf { it.size.toLong() } / 1024} KiB; audio ${tap.audio(101, t).size}")
                control(s, ch, 6001, linkedMapOf("cmd" to 1, "play_type" to 0, "device_sn" to sn, "play_speed" to 1, "session_id" to 125, "sensor_id" to 0))
                waitFor(4000, 20) { tap.seen.lastOrNull()?.let { ms() - it.at > 500 } ?: true }
                delay(1800)
            }
            out("non-media frames: ${tap.jsons.map { it.second.take(160) }.distinct().take(6)}")
            tap.close()
        }
    }
}
