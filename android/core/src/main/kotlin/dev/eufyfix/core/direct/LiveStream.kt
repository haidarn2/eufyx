package dev.eufyfix.core.direct

import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.Lens
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.VideoCodec
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

/**
 * Live view of a HomeBase-attached camera over a dedicated P2P session (SDK `LiveStream` + the T8030 own-session
 * rule, index.js 20391–20745, 18121–18170, 18723–18760).
 *
 * Start: 1350/1003 level-2 `{ClientOS, accountId, camera_type:0, entrytype:0, key, streamtype:2}` where `key` is our
 * fresh P-256 public point (X‖Y hex, "IOS") — or, if the station answers with plaintext keyframes, a 1024-bit RSA
 * modulus ("Android") on the next start. It is re-sent every 3 s until video flows, then only after 6 s of
 * silence. Stop: 1350/1004. Frames are delivered on the session's receive thread.
 *
 * A camera that is its own station (no HomeBase: [ownSession]) takes the SDK's own-session start instead
 * (`startLiveMedia` / `startLiveJson`, index.js ~18100–18245): outer 1700 `{commandType: 1000, data: {…, encryptkey}}`
 * level-2 sealed (frame type 10), where `encryptkey` is our RSA modulus that each keyframe's media key comes wrapped
 * in; held with a bare 1139 every 3 s once it flows; stopped with the 4-byte channel under 1004. Built from the SDK
 * alone, untested on hardware (no such camera here).
 *
 * Dual-lens S4 (`lens` non-null; research/probes-2.md §1): the camera remembers the last lens a start asked for and
 * gives it to starts that don't say, so every start says. One lens or picture-in-picture are start fields
 * ([lensFields]); both lenses stacked need the plain start followed by `1350/6202 {camera_id:0, channel_id,
 * msgType:16}` once its media flows (~0.35 s later the stacked picture comes, often 2688×3040 for ~2 s, then
 * 1280×1440). For 2 s after the switch a unit is passed on only while the latest keyframe was stacked, the unit that
 * answered the start included: a stacked one is the first picture at once, the remembered single lens waits for the
 * stacked keyframe, and a single-lens keyframe after a stacked one holds the picture until the next stacked one, so it
 * doesn't jump between one lens and two (after 2 s without one, the next keyframe of any shape opens it).
 */
internal class LiveStream(
    private val session: P2PSession,
    private val channel: Int,
    private val sink: MediaSink,
    @Volatile var audio: Boolean,
    private val log: (String) -> Unit,
    /** What a dual-lens camera should send; null for every other camera (today's start, untouched). */
    private val lens: Lens? = null,
    /** The camera is its own station (no HomeBase): the own-session start, keepalive and stop. */
    private val ownSession: Boolean = false,
    /**
     * A recording file on the station to play instead of live (APP_CMD_RECORD_VIEW, 1350/1025 `{key, filepath,
     * ClientOS, channel}`: the eufy plugin's event-clip open for a HomeBase 3 before 4.2.0.0). Same key exchange and
     * frames as live.
     */
    private val recordPath: String? = null,
    private val onStopped: () -> Unit = {},
) {
    companion object {
        /** Cameras that take the lens fields: the S4 (T8172). */
        fun isDualLens(model: String?) = model?.startsWith("T8172") == true

        /** The start fields that pick a lens (measured on the S4, firmware 1.1.1.6). BOTH: none (see 6202). */
        fun lensFields(lens: Lens): Map<String, Any?> = when (lens) {
            Lens.BOTH -> emptyMap()
            Lens.WIDE -> linkedMapOf("camera_type" to 0, "stitch_mode" to 1, "chn_list" to listOf(linkedMapOf("sensor" to 0, "cameraType" to 0)))
            Lens.PTZ -> linkedMapOf("camera_type" to 1, "stitch_mode" to 1, "chn_list" to listOf(linkedMapOf("sensor" to 1, "cameraType" to 1)))
            Lens.PIP_WIDE -> linkedMapOf(
                "stitch_mode" to 7, "station_video_type" to 2, "chn_list" to emptyList<Any>(),
                "pip_cord" to linkedMapOf("x1" to 650, "y1" to 650, "x2" to 1000, "y2" to 1000),
            )
            Lens.PIP_PTZ -> linkedMapOf("stitch_mode" to 7, "station_video_type" to 0, "chn_list" to emptyList<Any>())
        }

        /** Both lenses stacked: wide over PTZ, so the frame is about as tall as wide or taller (1280×1440, 2688×3040). */
        fun stacked(w: Int, h: Int) = w > 0 && h > w * 0.9f

        const val SWITCH_CMD = 6202
        const val RECORD_VIEW_CMD = 1025
        /** How long after asking for the stacked picture only what follows a stacked keyframe is shown, before whatever comes. */
        const val BOTH_WAIT_MS = 2_000L

        /**
         * BOTH after the switch: a unit is shown while the latest keyframe was stacked (`showing`), `waited` ms after
         * asking. The start's answer can be the recording's stacked keyframe with the remembered single lens right
         * behind it, so a single-lens keyframe closes the gate again until the next stacked one. Past [BOTH_WAIT_MS]
         * any keyframe opens it.
         */
        fun bothVerdict(showing: Boolean, keyframe: Boolean, w: Int, h: Int, waited: Long): BothGate {
            val late = waited >= BOTH_WAIT_MS
            if (!keyframe) return if (!showing) BothGate.HOLD else if (late) BothGate.OPEN else BothGate.SHOW
            return if (stacked(w, h)) (if (late) BothGate.OPEN else BothGate.SHOW) else if (late) BothGate.LATE else BothGate.HOLD
        }

        /** How long PTZ / picture-in-picture wait out recording keyframes before showing whatever comes. */
        const val PIP_WAIT_MS = 3_000L

        /** The own-session start's frame type (SDK `START_LIVE_FRAME_TYPE_L2`). */
        const val OWN_START_FRAME_TYPE = 10

        /**
         * The own-session START_LIVE body (SDK `startLiveJson`, every field byte-verified there against the eufy
         * app's own start): `encryptkey` is the RSA modulus the camera wraps each keyframe's media key with.
         */
        fun ownSessionStart(channel: Int, accountId: String, encryptKey: String, nowMs: Long): String = jsonString(linkedMapOf(
            "commandType" to Cmd.START_LIVE,
            "data" to linkedMapOf(
                "cmd" to Cmd.START_LIVE, "account_id" to accountId, "accountId" to accountId, "mValueStrSub" to accountId,
                "mChannel" to channel, "mValue3" to 0, "mValue5" to 0, "msg_id" to 1, "camera_type" to 0, "entrytype" to 0,
                "extValue" to Cmd.START_LIVE, "ivalue" to 1, "restore" to 0, "streamtype" to 2, "video_type" to 12,
                "timestamp" to nowMs, "transaction" to nowMs.toString(), "encryptkey" to encryptKey,
            ),
        ))

        /** The own-session stop body: the channel as a little-endian uint32. */
        fun ownSessionStop(channel: Int): ByteArray = byteArrayOf(channel.toByte(), (channel shr 8).toByte(), (channel shr 16).toByte(), (channel shr 24).toByte())
    }

    /** What the BOTH gate does with one unit ([bothVerdict]). */
    enum class BothGate {
        /** Not shown. */
        HOLD,
        /** Shown, and the gate stays (before [BOTH_WAIT_MS]). */
        SHOW,
        /** Shown, and the gate is done: a stacked picture past the wait. */
        OPEN,
        /** Shown, and the gate is done: the wait passed without a stacked keyframe. */
        LATE,
    }

    /** BOTH: the 6202 is due at the next video unit (after each start). */
    @Volatile private var switchDue = false
    /** BOTH: output gated (see [bothVerdict]) until 2 s after the switch; `switchSentAt` 0 = not asked yet. */
    @Volatile private var bothGate = lens == Lens.BOTH
    private var switchSentAt = 0L
    /** BOTH: the latest keyframe since the switch was stacked, so the units after it are shown. */
    private var bothShowing = false
    /**
     * PTZ and picture-in-picture: a start can open with a keyframe of the recording stream (both lenses stacked, or the
     * wide lens at 3840×2160): the wrong picture for these (PTZ: only the latter). Held back until a live-sized one-lens keyframe,
     * [PIP_WAIT_MS] at most; `pipGateSince` = the start. (Wide needs none: a stacked frame is cropped to its top.)
     */
    @Volatile private var pipGate = false
    private var pipGateSince = 0L
    private val ecc = Crypto.generateEc()
    private val decoder = VideoFrameDecoder(ecc.privateKey)
    private var rsa: Crypto.RsaPair? = null
    // An own-session camera wraps its media keys in the RSA modulus of the start (it is never offered a P-256 key).
    private var startKey = if (ownSession) "rsa" else "ecc"
    private var keyAnswered = false
    private var unitOpenedBy = "plain"
    // Live pieces seen on a HomeBase 3 are whole units up to ~330 KB; accept both known split sizes to be safe.
    private val assembler = AccessUnitAssembler(intArrayOf(AccessUnitAssembler.HB2_CHUNK, AccessUnitAssembler.HB3_CHUNK)) { awaitingKeyframe = true }
    @Volatile private var awaitingKeyframe = false
    private var params: AnnexB.ParamSets? = null
    /** The latest keyframe's picture size from its SPS (null: none parsed yet). */
    private var spsSize: Pair<Int, Int>? = null
    /** Units held back waiting for the picture asked for (BOTH, PTZ, PiP). */
    var gatedUnits = 0L
        private set
    private var codec: VideoCodec = VideoCodec.H264
    private var width = 0
    private var height = 0
    @Volatile private var lastMediaAt = 0L
    @Volatile private var flowing = false
    private val stoppedFlag = java.util.concurrent.atomic.AtomicBoolean(false)
    private val stopped get() = stoppedFlag.get()
    private val timer = Executors.newSingleThreadScheduledExecutor { r -> Thread(r, "live-ka-$channel").apply { isDaemon = true } }
    private var ka: ScheduledFuture<*>? = null
    val startedAt = System.currentTimeMillis()
    @Volatile var firstFrameMs: Long? = null
        private set
    var videoUnits = 0L
        private set
    var audioFrames = 0L
        private set
    var droppedUnits = 0L
        private set
    private var clockBase: Pair<Long, Long>? = null // (camera ts, wall ms) when the stamp isn't epoch ms
    private var lastVideoTs = 0L

    private val frameListener: (P2PFrame) -> Unit = { f -> onFrame(f) }
    private val gapListener: () -> Unit = { assembler.discard(); awaitingKeyframe = true }

    fun start(): LiveStream {
        session.frameListeners += frameListener
        session.videoGapListeners += gapListener
        session.closeListeners += { if (!stopped) finish(IllegalStateException("P2P session ended: ${session.closeReason}")) }
        sendStart()
        ka = timer.scheduleWithFixedDelay({ tick() }, 1000, 1000, TimeUnit.MILLISECONDS)
        return this
    }

    private var lastStartAt = 0L
    /** Since when we've been waiting for media: the start, or the last re-assert after a stall. */
    private var awaitingSince = startedAt

    private fun tick() {
        if (stopped) return
        val now = System.currentTimeMillis()
        if (!flowing) {
            if (now - lastStartAt >= 3000) sendStart()
            if (now - awaitingSince > 25_000) finish(IllegalStateException("the camera sent no video"))
        } else if (now - lastMediaAt > 6000) {
            log("[live ch$channel] no media for ${now - lastMediaAt} ms: re-asserting the stream")
            flowing = false
            awaitingSince = now
            sendStart()
        } else if (ownSession && now - lastStartAt >= 3000) {
            // An own-session stream needs its keepalive (the SDK measured one go quiet at 13.6 s without it).
            lastStartAt = now
            session.sendCommand(Cmd.STREAM_KEEPALIVE, channel)
        }
        if (!session.isConnected) finish(IllegalStateException("P2P session lost"))
    }

    private fun sendStart() {
        lastStartAt = System.currentTimeMillis()
        val key: String
        val clientOs: String
        if (startKey == "ecc") {
            key = ecc.publicUncompressed.hex(1, 64); clientOs = "IOS"
        } else {
            val r = rsa ?: Crypto.generateRsa1024().also { rsa = it }
            key = r.modulusHex; clientOs = "Android"
        }
        if (ownSession && recordPath == null) {
            val body = ownSessionStart(channel, session.adminUserId, key, System.currentTimeMillis())
            if (!session.sendRawLevel2(body.toByteArray(), channel, Cmd.CONTROL_PAYLOAD, signCode = 8, streamId = OWN_START_FRAME_TYPE)) {
                log("[live ch$channel] own-session start not sent (no level-2 key)")
            }
            return
        }
        if (recordPath != null) {
            val ok = session.sendMediaPayloadLevel2(RECORD_VIEW_CMD, channel, linkedMapOf("key" to key, "filepath" to recordPath, "ClientOS" to clientOs, "channel" to channel))
            if (!ok) log("[record ch$channel] open not sent (no level-2 key)")
            return
        }
        val payload = linkedMapOf<String, Any?>(
            "ClientOS" to clientOs, "accountId" to session.adminUserId, "camera_type" to 0, "entrytype" to 0,
            "key" to key, "streamtype" to 2,
        )
        lens?.let { payload.putAll(lensFields(it)) }
        if (lens == Lens.BOTH) {
            // A (re)start goes back to the remembered lens: ask for both again once it flows, and hold the output.
            switchDue = true
            synchronized(this) { bothGate = true; switchSentAt = 0L; bothShowing = false }
        }
        if (lens == Lens.PTZ || lens == Lens.PIP_WIDE || lens == Lens.PIP_PTZ) synchronized(this) { pipGate = true; pipGateSince = System.currentTimeMillis() }
        if (!session.sendMediaPayloadLevel2(Cmd.START_REALTIME_MEDIA, channel, payload)) log("[live ch$channel] start not sent (no level-2 key)")
        else if (lens != null && lastLoggedLens != lens) { lastLoggedLens = lens; log("[live ch$channel] lens ${lens.id}") }
    }

    private var lastLoggedLens: Lens? = null

    /** BOTH: the start's media flows: ask for both lenses (on this session: the switch is per stream). */
    private fun sendSwitch() {
        switchDue = false
        val ok = session.sendControlLevel2(SWITCH_CMD, channel, linkedMapOf("camera_id" to 0, "channel_id" to channel, "msgType" to 16), mValue3 = 0)
        synchronized(this) { switchSentAt = System.currentTimeMillis() }
        log("[live ch$channel] both lenses asked for (6202)${if (ok) "" else ": not sent"} at +${System.currentTimeMillis() - startedAt} ms")
    }

    /** PTZ / PiP: whether this unit opens (or is past) the gate: the first live-sized one-lens keyframe (or any after the wait). */
    private fun passesPipGate(keyframe: Boolean, w: Int, h: Int): Boolean = synchronized(this) {
        if (!pipGate) return true
        if (!keyframe) return false
        val waited = System.currentTimeMillis() - pipGateSince
        // (PTZ can show a stacked one: it is cropped to its bottom lens, the PTZ.)
        val recording = if (stacked(w, h)) lens != Lens.PTZ else w > 1920
        if (recording && waited < PIP_WAIT_MS) return false
        pipGate = false
        if (recording) log("[live ch$channel] ${lens?.id}: still ${w}x$h after $waited ms, showing it")
        return true
    }

    /** BOTH: whether this unit is shown (see [bothVerdict]); logs the picture coming and going. */
    private fun passesBothGate(keyframe: Boolean, w: Int, h: Int): Boolean = synchronized(this) {
        if (!bothGate) return true
        if (switchSentAt == 0L) return false
        val waited = System.currentTimeMillis() - switchSentAt
        val verdict = bothVerdict(bothShowing, keyframe, w, h, waited)
        when (verdict) {
            BothGate.HOLD -> if (bothShowing) log("[live ch$channel] a ${w}x$h keyframe after both lenses: held until the next stacked one")
            BothGate.SHOW, BothGate.OPEN -> if (!bothShowing) log("[live ch$channel] both lenses on screen ${w}x$h, $waited ms after asking")
            BothGate.LATE -> log("[live ch$channel] no stacked picture $waited ms after asking: showing ${w}x$h")
        }
        bothShowing = verdict != BothGate.HOLD
        if (verdict == BothGate.OPEN || verdict == BothGate.LATE) bothGate = false
        verdict != BothGate.HOLD
    }

    private fun onFrame(f: P2PFrame) {
        if (stopped) return
        if (f.commandId != Cmd.VIDEO_FRAME && f.commandId != Cmd.AUDIO_FRAME) return
        if (f.channel != channel) return
        lastMediaAt = System.currentTimeMillis()
        if (f.commandId == Cmd.VIDEO_FRAME) onVideo(f) else if (audio) onAudio(f.raw)
    }

    private fun annexbOf(p: ByteArray, signCode: Int): ByteArray? {
        decoder.decode(p)?.let { if (AccessUnitAssembler.beginsAccessUnit(it)) unitOpenedBy = "ecc"; return it }
        val len = VideoHeader.payloadLength(p)
        // RSA-wrapped key (own-session style): [hdr 22][RSA(key) 128][?][ECB first 128 bytes][clear tail]
        val r = rsa
        if (signCode > 0 && len >= 128 && r != null && p.size >= 151) {
            val key = Crypto.rsaPkcs1Decrypt(r.privateKey, p, 22, 128)
            if (key != null && key.size >= 16) {
                val use256 = key.size >= 32
                val k = key.copyOf(if (use256) 32 else 16)
                val end = minOf(p.size, 151 + len)
                if (end - 151 >= 128) {
                    val head = Crypto.aesEcb(false, k, p, 151, 128)
                    val out = ByteArray(end - 151)
                    System.arraycopy(head, 0, out, 0, 128)
                    System.arraycopy(p, 151 + 128, out, 128, end - 151 - 128)
                    unitOpenedBy = "rsa"
                    return out
                }
            }
        }
        if (p.size > 22) {
            val end = minOf(p.size, 22 + len)
            if (end - 22 >= 4 && p[22] == 0.toByte() && p[23] == 0.toByte() && (p[24] == 1.toByte() || (p[24] == 0.toByte() && p[25] == 1.toByte()))) {
                unitOpenedBy = if (signCode > 0) "rsa" else "plain"
                return p.copyOfRange(22, end)
            }
        }
        return null
    }

    private var debugFrames = if (System.getenv("EUFY_DEBUG") != null) 12 else 0
    private var maxPiece = 0

    private fun onVideo(f: P2PFrame) {
        val r = f.raw
        if (r.size >= 22) {
            val pl = VideoHeader.payloadLength(r)
            if (pl > maxPiece) { maxPiece = pl; if (pl >= 60_000) log("[live ch$channel] largest piece so far: $pl bytes") }
            if (debugFrames > 0) {
                debugFrames--
                log("[live ch$channel] frame sign=${f.signCode} len=$pl/${r.size} key=${VideoHeader.keyframe(r)} seq=${VideoHeader.sequence(r)} ${VideoHeader.width(r)}x${VideoHeader.height(r)} ts32=${VideoHeader.timestamp32(r)} ts48=${VideoHeader.stamp48(r)} now=${System.currentTimeMillis()} hdr=${r.hex(0, 22)}")
            }
        }
        val u = assembler.push(f.raw) { annexbOf(it, f.signCode) } ?: return
        // BOTH: the unit that asks for both lenses is the start's answer, from before the switch (the remembered single
        // lens, or a stacked keyframe: the recording's, followed by single-lens frames, or both lenses already). The
        // gate shows it only if it is a stacked keyframe.
        if (switchDue) sendSwitch()
        if (awaitingKeyframe) {
            if (!u.keyframe) return
            awaitingKeyframe = false
        }
        var data = u.data
        if (u.keyframe) {
            AnnexB.sniffCodec(data)?.let { codec = it }
            val found = AnnexB.paramSets(data)
            if (found != null) params = found
            else params?.let { data = AnnexB.prefix(it, data) } // keyframes must carry their parameter sets
            // The size is the keyframe's own SPS (a start can open with the recording's 2688×3040 keyframe before
            // the layout asked for; the S4 also steps 1280→1920 wide by itself): delta frames inherit it.
            params?.sps?.lastOrNull()?.let { AnnexB.geometry(codec, it) }.let { spsSize = it }
            settleKey()
        }
        if (!u.keyframe && params == null) return // nothing decodable before the first keyframe
        var w = spsSize?.first ?: u.width
        var h = spsSize?.second ?: u.height
        if (w <= 0 || h <= 0) { w = u.width; h = u.height }
        flowing = true
        if (!passesBothGate(u.keyframe, w, h) || !passesPipGate(u.keyframe, w, h)) { gatedUnits++; return }
        width = w; height = h
        if (firstFrameMs == null) {
            firstFrameMs = System.currentTimeMillis() - startedAt
            log("[live ch$channel] first frame after ${firstFrameMs} ms (${codec.name} ${w}x$h, key via $unitOpenedBy)")
        }
        videoUnits++
        val ts = timestampOf(u)
        lastVideoTs = ts
        sink.onVideo(codec, u.keyframe, ts, w, h, data)
    }

    /** Epoch ms: the HomeBase's 6-byte stamp when it is one, else the camera's ms clock anchored to arrival. */
    private fun timestampOf(u: AccessUnit): Long {
        val now = System.currentTimeMillis()
        if (kotlin.math.abs(u.stamp48 - now) < 86_400_000L) return u.stamp48
        val base = clockBase ?: (u.timestamp32 to now).also { clockBase = it }
        val d = (u.timestamp32 - base.first) and 0xffffffffL
        if (d > 3_600_000L) { clockBase = u.timestamp32 to now; return now }
        return base.second + d
    }

    private fun settleKey() {
        if (keyAnswered) return
        if (unitOpenedBy == "plain" && startKey == "ecc") {
            // A plaintext keyframe answered the P-256 offer: start again with RSA, as the SDK does.
            log("[live ch$channel] plaintext keyframe answered the P-256 offer: restarting with RSA")
            startKey = "rsa"
            sendStart()
            return
        }
        keyAnswered = true
    }

    private fun onAudio(frame: ByteArray) {
        val c = Audio.codecOf(frame) ?: return
        val body = if (Audio.isSealed(frame) && decoder.mediaKey != null) decoder.openAudio(frame) else if (frame.size > Audio.HEADER) frame.copyOfRange(Audio.HEADER, frame.size) else null
        if (body == null || body.isEmpty()) return
        if (params == null || (bothGate && !bothShowing) || pipGate) return
        audioFrames++
        sink.onAudio(if (lastVideoTs > 0) lastVideoTs else System.currentTimeMillis(), body, c)
    }

    private fun finish(error: Throwable?, notify: Boolean = true) {
        // From the tick thread, the pump (session closed) or the app: only the first one ends it.
        if (!stoppedFlag.compareAndSet(false, true)) return
        ka?.cancel(false)
        timer.shutdown()
        session.frameListeners -= frameListener
        session.videoGapListeners -= gapListener
        try {
            if (session.isConnected) {
                if (ownSession) session.sendRawLevel2(ownSessionStop(channel), channel, Cmd.STOP_REALTIME_MEDIA, signCode = 8)
                else session.sendMediaPayloadLevel2(Cmd.STOP_REALTIME_MEDIA, channel, emptyMap<String, Any>())
            }
        } catch (_: Exception) {}
        log("[live ch$channel] stopped: ${videoUnits} video${if (gatedUnits > 0) " (+$gatedUnits held back for the lens asked for)" else ""}, ${audioFrames} audio, first frame ${firstFrameMs} ms${error?.let { ", error: ${it.message}" } ?: ""}")
        if (notify) try { sink.onEnd(error) } catch (_: Exception) {}
        onStopped()
    }

    /** Stop at the app's request (the sink is not told: it asked). */
    fun stop() = finish(null, notify = false)

}
