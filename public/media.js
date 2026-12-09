// eufyX web — the stream players.
//
//  - FramePlayer: low-latency live and 24/7 playback. Every access unit over a WebSocket → WebCodecs
//    VideoDecoder → canvas, paced by the camera's own clock through an adaptive jitter buffer.
//  - LivePlayer: the compatible live fallback, fragmented MP4 over a WebSocket into Media Source Extensions.
//
// Both report a `phase` ("idle" | "connecting" | "playing" | "ended" | "error") through onState(), and keep the
// numbers the player's stats panel shows.

import { wsUrl, enc } from "./util.js";

export const lowLatencySupported = "VideoDecoder" in window && "EncodedVideoChunk" in window;

/** A live error that retrying won't fix: the camera is switched off. */
const isCameraOff = (msg) => msg?.name === "CameraDisabledError" || /disabled|switched off/i.test(String(msg?.error ?? ""));

const VIDEO_CODECS = {
  h265: ["hev1.1.6.L153.B0", "hvc1.1.6.L153.B0", "hev1.1.6.L153.90", "hev1.2.4.L153.B0"],
  h264: ["avc1.640033", "avc1.4d0033", "avc1.42e033"],
};

const configCache = new Map(); // codec → chosen config (asking the browser again costs a stream start a frame)
async function pickDecoderConfig(codec) {
  if (configCache.has(codec)) return configCache.get(codec);
  const cfg = await findDecoderConfig(codec);
  if (cfg) configCache.set(codec, cfg);
  return cfg;
}

async function findDecoderConfig(codec) {
  for (const c of VIDEO_CODECS[codec] ?? []) {
    const cfg = { codec: c, hardwareAcceleration: "prefer-hardware", optimizeForLatency: true };
    try {
      if ((await VideoDecoder.isConfigSupported(cfg)).supported) return cfg;
    } catch {}
  }
  return null;
}

/** G.711 A-law → linear float. */
const ALAW = (() => {
  const t = new Float32Array(256);
  for (let i = 0; i < 256; i++) {
    const a = i ^ 0x55;
    let t2 = (a & 0x0f) << 4;
    const seg = (a & 0x70) >> 4;
    if (seg === 0) t2 += 8;
    else if (seg === 1) t2 += 0x108;
    else t2 = (t2 + 0x108) << (seg - 1);
    t[i] = (a & 0x80 ? t2 : -t2) / 32768;
  }
  return t;
})();

// ------------------------------------------------------------------------------------------
// Low-latency player.
//
// Frames are paced by the camera's own clock (sourceTimestamp, ms) through an adaptive jitter buffer: each frame
// is shown at  source time + fastest-seen transit + jitter allowance, where the allowance follows the recent
// 95th-percentile lateness. A clean link plays ~100 ms behind; a hiccupy one (S4 on MultiBridge) widens it just
// enough to hide the gaps, then shrinks back.
// ------------------------------------------------------------------------------------------

export class FramePlayer {
  constructor(canvas) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.view = "both"; // a stacked frame's crop: "both" | "wide" (top sensor) | "ptz" (bottom sensor)
    this.liveLens = "both"; // live on the S4: the lens asked of the camera (see lib/lens.mjs)
    this.phase = "idle";
    this.error = null;
    // Hooks the owner sets: onState(), onFirstFrame(), onPosition(ms), onFlush(), onEnded(), onError(msg) → handled?
    this.queue = [];
    this.resetStats();
  }

  resetStats() {
    this.stats = { shown: 0, dropped: 0, delays: [], stalls: 0, longestStall: 0, lastStallAt: 0, shownAt: [] };
    this.rxBytes = 0;
    this.lastVideoAt = 0;
    this.firstFrameMs = 0;
    this.lastShownAt = 0;
  }

  setPhase(p, error = null) {
    this.phase = p;
    this.error = error;
    this.onState?.();
  }

  get live() {
    return !this.playback;
  }

  /**
   * `playback: {t, speed, audio}` streams the HomeBase's 24/7 recording from unix second `t` instead of live; then
   * seek() / setSpeed() / setAudio() / pause() / resume() steer it without reconnecting. `playback: {underway: {at,
   * path}}` streams the recording still being written around unix second `at` (pause / resume only).
   */
  start(sn, { playback = null, keepRetries = false } = {}) {
    const retries = this.retries;
    const muted = !this.audioCtx;
    this.stop();
    this.retries = keepRetries ? retries : [];
    this.sn = sn;
    this.playback = playback;
    this.position = null; // recorded time (epoch ms) of the frame on screen, in playback
    this.paused = false;
    this.t0 = performance.now();
    this.queue = []; // decoded VideoFrames waiting for their display time
    this.recvBySrc = new Map(); // source ts → server receive time (delay readout / recorded time)
    this.base = null; // fastest seen (arrival − source), ms
    this.lateness = []; // recent (arrival − source − base), ms
    this.jitter = 150; // current allowance, ms
    this.needKey = true;
    this.pendingMedia = null;
    this.configJob = null;
    this.liveError = null;
    this.firstShown = false;
    this.resetStats();
    this.audioInfo = null;
    this.setPhase("connecting");
    if (!muted && keepRetries) this.setMuted(false);

    const uw = playback?.underway;
    const path = uw
      ? `/ws/underway?sn=${enc(sn)}&at=${Math.floor(uw.at)}${uw.path ? `&path=${enc(uw.path)}` : ""}`
      : playback
      ? `/ws/playback?sn=${enc(sn)}&t=${Math.floor(playback.t)}&speed=${playback.speed ?? 1}&audio=${playback.audio ? 1 : 0}`
      : `/ws/live?mode=frames&sn=${enc(sn)}&lens=${enc(this.liveLens ?? "both")}`;
    const ws = (this.ws = new WebSocket(wsUrl(path)));
    ws.binaryType = "arraybuffer";
    this.outbox = [];
    ws.onopen = () => {
      for (const m of this.outbox.splice(0)) ws.send(m);
    };
    ws.onmessage = (ev) => {
      if (this.ws !== ws) return;
      if (typeof ev.data === "string") this.onControl(JSON.parse(ev.data));
      else this.onMedia(ev.data);
    };
    ws.onclose = () => {
      if (this.ws !== ws || this.failed) return;
      if (!this.playback && this.reconnect(sn)) return;
      if (this.liveError) return this.fail(this.liveError); // retries used up: say why
      if (this.phase !== "ended") {
        const why = !this.firstShown ? "Couldn't connect to the camera." : this.playback ? (this.ended ? null : "Playback stopped.") : "The live stream keeps dropping.";
        this.setPhase("ended", why);
      }
    };
    const loop = () => {
      if (this.ws !== ws) return;
      this.render();
      this.raf = requestAnimationFrame(loop);
    };
    this.raf = requestAnimationFrame(loop);
  }

  async onControl(msg) {
    if (msg.type === "config") {
      if (!msg.width || !msg.height) return; // geometry not stated yet; the next announcement will
      const ws = this.ws;
      if (this.configJob) {
        // Another announcement while the browser still answers the last one: wait for that decoder (starting over
        // would drop the keyframe kept meanwhile), then treat this one as a change to it.
        await this.configJob;
        if (this.ws !== ws || this.failed) return;
      }
      if (msg.codec !== this.codec || !this.decoder || this.decoder.state === "closed") {
        this.codec = msg.codec;
        // The server sends the first keyframe right behind this: keep what arrives while the browser answers
        // (dropping it cost a whole GOP, ~2 s, before the first picture; and a held seek showed nothing).
        this.pendingMedia = [];
        const job = (this.configJob = pickDecoderConfig(msg.codec));
        const cfg = await job;
        if (this.ws !== ws) return; // stopped or restarted meanwhile
        if (this.configJob === job) this.configJob = null;
        const pending = this.pendingMedia ?? [];
        this.pendingMedia = null;
        if (!cfg) return this.fail(`This browser can't decode ${msg.codec} with WebCodecs.`);
        this.decoderConfig = cfg;
        this.makeDecoder();
        this.width = msg.width;
        this.height = msg.height;
        for (const buf of pending) this.onMedia(buf);
        return;
      } else if (msg.width !== this.width || msg.height !== this.height) {
        // Resolution change: reconfigure; the frame that follows is a keyframe with new parameter sets.
        this.decoder.configure(this.decoderConfig);
        this.needKey = true;
      }
      this.width = msg.width;
      this.height = msg.height;
    } else if (msg.type === "first-frame") {
      this.serverStartupMs = msg.startupMs;
    } else if (msg.type === "error") {
      if (this.onError?.(msg)) return;
      const why = `${msg.error}${msg.stage ? ` (${msg.stage})` : ""}`;
      // Live: a start that failed or a stream that broke gets the same bounded retries as a drop (the close below
      // reconnects). A camera that's switched off won't come back by retrying.
      if (!this.playback && !isCameraOff(msg)) {
        this.liveError = why;
        this.ws?.close();
        return;
      }
      this.fail(why);
    } else if (msg.type === "flush") {
      // A seek: drop decoded and in-flight frames of the old position; the next frame is a keyframe.
      for (const f of this.queue) f.close();
      this.queue = [];
      if (this.decoderConfig) this.makeDecoder();
      this.base = null;
      this.lateness = [];
      this.audioNext = 0;
      this.position = null;
      this.ended = false;
      if (this.phase === "ended") this.setPhase("playing");
      this.onFlush?.();
    } else if (msg.type === "ended") {
      if (!this.playback) return; // live: the close that follows reconnects
      this.ended = true;
      this.setPhase("ended");
      this.onEnded?.();
    }
  }

  /** A control message; one sent while the socket is still opening goes out as soon as it's open. */
  send(msg) {
    const ws = this.ws;
    if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(msg));
    else if (ws?.readyState === WebSocket.CONNECTING) {
      // A newer seek replaces an older one still waiting.
      if (msg.type === "seek") this.outbox = this.outbox.filter((m) => !m.includes('"seek"'));
      this.outbox.push(JSON.stringify(msg));
    }
  }

  get open() {
    return this.ws?.readyState === WebSocket.OPEN || this.ws?.readyState === WebSocket.CONNECTING;
  }

  /** Playback: jump to recorded time `ms` (epoch ms). `hold` shows that frame and stays paused. */
  seek(ms, hold = false) {
    this.send({ type: "seek", t: Math.floor(ms), hold });
    // The server holds (or plays) from here: keep ours in step, or resume() would think it's already playing.
    if (this.playback && this.paused !== !!hold) {
      this.paused = !!hold;
      if (hold) this.audioCtx?.suspend();
      else {
        this.base = null;
        this.lateness = [];
        this.audioCtx?.resume();
        this.audioNext = 0;
      }
    }
  }

  /**
   * Live on the S4: ask for another lens on the running stream (switched in place by the server; the picture on
   * screen stays until the new layout's first keyframe, whose size comes in a config message). Kept for reconnects.
   */
  setLens(lens) {
    this.liveLens = lens;
    if (!this.playback) this.send({ type: "lens", lens });
  }

  setSpeed(v) {
    if (this.playback) this.playback.speed = v;
    this.send({ type: "speed", value: v });
  }

  /** Playback sound: the server switches to the HomeBase's audio feed (1× only). */
  setAudio(on) {
    this.setMuted(!on);
    if (this.playback) this.playback.audio = on;
    this.send({ type: "audio", on });
  }

  /**
   * Live only: the camera ended the stream (Wi-Fi drop, SDK teardown…). Start it again, a few times a minute at
   * most, backing off, so the view recovers by itself. Returns false once the retries are used up.
   */
  reconnect(sn) {
    const now = Date.now();
    this.retries = (this.retries ?? []).filter((t) => now - t < 60_000);
    if (this.retries.length >= 5) return false;
    this.retries.push(now);
    const ws = this.ws;
    this.setPhase("connecting", "Reconnecting…");
    clearTimeout(this.retryTimer);
    const hadSound = !!this.audioCtx;
    this.retryTimer = setTimeout(() => {
      if (this.ws !== ws) return;
      this.start(sn, { keepRetries: true });
      if (hadSound) this.setMuted(false);
    }, 800 * 2 ** Math.min(3, this.retries.length - 1));
    return true;
  }

  /** Playback only: hold the picture (the server stops releasing frames) and carry on later. */
  pause() {
    if (!this.playback || this.paused) return;
    this.paused = true;
    this.send({ type: "pause" });
    this.audioCtx?.suspend();
  }

  resume() {
    if (!this.playback || !this.paused) return;
    this.paused = false;
    this.base = null; // arrival vs. recorded clock restarts after the pause
    this.lateness = [];
    this.send({ type: "resume" });
    this.audioCtx?.resume();
    this.audioNext = 0;
  }

  makeDecoder() {
    try {
      this.decoder?.close();
    } catch {}
    this.decoder = new VideoDecoder({
      output: (frame) => this.onDecoded(frame),
      error: (e) => {
        console.warn("[eufyx] decoder error, resyncing at next keyframe", e);
        this.makeDecoder();
      },
    });
    this.decoder.configure(this.decoderConfig);
    this.needKey = true;
  }

  onMedia(buf) {
    this.rxBytes += buf.byteLength;
    const dv = new DataView(buf);
    const kind = dv.getUint8(0);
    const arrival = performance.now();
    if (kind === 2) return this.onAudio(dv.getUint8(2), new Uint8Array(buf, 16), arrival);
    if (kind === 1 && this.pendingMedia) {
      this.rxBytes -= buf.byteLength; // counted when replayed
      if ((dv.getUint8(1) & 1) === 1) this.pendingMedia = []; // from the newest keyframe on
      this.pendingMedia.push(buf);
      return;
    }
    if (kind !== 1 || !this.decoder || this.decoder.state !== "configured") return;
    this.lastVideoAt = arrival;

    const key = (dv.getUint8(1) & 1) === 1;
    if (this.needKey && !key) return;
    this.needKey = false;

    let src = dv.getUint32(4);
    const serverRecv = dv.getFloat64(8);
    if (!src) src = Math.round(arrival); // no camera clock: pace by arrival instead
    src = this.unwrap(src);

    // Jitter tracking against the camera clock.
    const transit = arrival - src;
    if (this.base === null || transit < this.base) this.base = transit;
    this.base += 0.002; // let the floor creep up slowly so a clock drift or reset can't pin it forever
    this.lateness.push(transit - this.base);
    if (this.lateness.length > 150) this.lateness.shift(); // ~10 s at 15 fps

    this.recvBySrc.set(src, serverRecv);
    if (this.recvBySrc.size > 300) this.recvBySrc.delete(this.recvBySrc.keys().next().value);

    // Don't let the decoder backlog grow without bound if the tab was hidden etc.
    if (this.decoder.decodeQueueSize > 30 && !key) {
      this.needKey = true; // later deltas would decode against the missing one: wait for a keyframe
      this.stats.dropped++;
      return;
    }
    this.decoder.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp: src * 1000, data: new Uint8Array(buf, 16) }));
  }

  /** 32-bit ms camera clock → monotonic; reset pacing if the clock jumps (new session, wrap). */
  unwrap(src) {
    if (this.lastSrc === undefined) {
      this.lastSrcRaw = src;
      this.lastSrc = src;
      return src;
    }
    let d = src - this.lastSrcRaw;
    if (d < -(2 ** 31)) d += 2 ** 32; // u32 wrap
    if (d < -1000 || d > 10000) {
      // Camera clock reset or jumped: splice the timeline and relearn the transit floor.
      d = 66;
      this.base = null;
      this.lateness = [];
    }
    this.lastSrcRaw = src;
    this.lastSrc += Math.max(d, 0);
    return this.lastSrc;
  }

  onDecoded(frame) {
    this.queue.push(frame);
    if (this.queue.length > 60) {
      this.queue.shift().close();
      this.stats.dropped++;
    }
  }

  render() {
    if (!this.queue.length || this.base === null) return;
    // Allowance follows the 95th percentile of recent lateness, eased so it doesn't twitch.
    if (this.lateness.length > 10) {
      if (this.latenessKey !== this.lateness.length + this.base) {
        this.latenessKey = this.lateness.length + this.base; // base creeps with every frame received
        const s = [...this.lateness].sort((a, b) => a - b);
        this.jitterTarget = Math.min(1500, Math.max(60, s[Math.floor(s.length * 0.95)] + 30));
      }
      const target = this.jitterTarget;
      this.jitter += (target - this.jitter) * (target > this.jitter ? 0.2 : 0.01);
    }
    const now = performance.now();
    let show = null;
    while (this.queue.length && this.queue[0].timestamp / 1000 + this.base + this.jitter <= now) {
      if (show) {
        show.close();
        this.stats.dropped++;
      }
      show = this.queue.shift();
    }
    if (!show) return;

    // Dual-lens cameras (S4) send both sensors stacked in one frame; `view` crops to one of them.
    const fw = show.displayWidth;
    const fh = show.displayHeight;
    this.frameW = fw;
    this.frameH = fh;
    const half = this.view !== "both" && fh > fw * 0.9;
    const sy = half && this.view === "ptz" ? Math.round(fh / 2) : 0;
    const hh = half ? Math.round(fh / 2) : fh;
    if (this.canvas.width !== fw || this.canvas.height !== hh) {
      this.canvas.width = fw;
      this.canvas.height = hh;
    }
    this.ctx.drawImage(show, 0, sy, fw, hh, 0, 0, fw, hh);
    const src = show.timestamp / 1000;
    const recv = this.recvBySrc.get(src);
    if (this.playback) {
      if (recv) {
        this.position = recv;
        this.onPosition?.(recv);
      }
    } else if (recv) {
      this.stats.delays.push(Date.now() - recv);
      if (this.stats.delays.length > 60) this.stats.delays.shift();
    }
    // Stalls: more than a second between pictures while it should be playing.
    if (this.lastShownAt && !this.paused) {
      const gap = now - this.lastShownAt;
      if (gap > 1000) {
        this.stats.stalls++;
        this.stats.longestStall = Math.max(this.stats.longestStall, gap);
        this.stats.lastStallAt = Date.now();
      }
    }
    this.lastShownAt = now;
    this.stats.shown++;
    this.stats.shownAt.push(now);
    while (this.stats.shownAt.length && now - this.stats.shownAt[0] > 2000) this.stats.shownAt.shift();
    show.close();

    if (!this.firstShown) {
      this.firstShown = true;
      this.firstFrameMs = performance.now() - this.t0;
      this.setPhase("playing");
      this.onFirstFrame?.();
    }
  }

  /** Frames shown per second, over the last 2 s. */
  fps() {
    const a = this.stats.shownAt;
    if (a.length < 2) return 0;
    if (performance.now() - a.at(-1) > 1500) return 0;
    return ((a.length - 1) * 1000) / (a.at(-1) - a[0]);
  }

  /** Average delay behind the HomeBase (live), ms. */
  delayMs() {
    const d = this.stats.delays;
    return d.length ? Math.round(d.reduce((x, y) => x + y, 0) / d.length) : 0;
  }

  // --- audio (only decoded while unmuted) ------------------------------------------------------------
  setMuted(muted) {
    if (muted) {
      this.audioCtx?.close();
      this.audioCtx = null;
      try {
        this.audioDecoder?.close();
      } catch {}
      this.audioDecoder = null;
      return;
    }
    if (this.audioCtx) return;
    this.audioCtx = new AudioContext({ sampleRate: 16000, latencyHint: "interactive" });
    this.audioNext = 0;
  }

  /** Sound queued ahead, ms (stats). */
  audioQueueMs() {
    const ctx = this.audioCtx;
    if (!ctx || !this.audioNext) return 0;
    return Math.max(0, Math.round((this.audioNext - ctx.currentTime) * 1000));
  }

  onAudio(codecId, data, arrival) {
    this.audioInfo ??= { codec: codecId === 1 ? "G.711 A-law" : codecId === 0 ? "AAC" : "AAC-ELD", rate: codecId === 1 ? 8000 : 16000, frames: 0 };
    this.audioInfo.frames++;
    if (!this.audioCtx) return;
    if (codecId === 1) return this.playPcm(Float32Array.from(data, (b) => ALAW[b]), 8000);
    if (codecId !== 0) return; // aac-eld: not handled
    if (this.audioDecoder?.state === "closed") this.audioDecoder = null; // it closes on an error: make another
    if (!this.audioDecoder) {
      this.audioDecoder = new AudioDecoder({
        output: (ad) => {
          const pcm = new Float32Array(ad.numberOfFrames);
          ad.copyTo(pcm, { planeIndex: 0, format: "f32-planar" });
          this.playPcm(pcm, ad.sampleRate);
          ad.close();
        },
        error: (e) => console.warn("[eufyx] audio decoder error", e),
      });
      this.audioDecoder.configure({ codec: "mp4a.40.2", sampleRate: 16000, numberOfChannels: 1 }); // ADTS in-band
    }
    if (this.audioDecoder.state === "configured") {
      this.audioDecoder.decode(new EncodedAudioChunk({ type: "key", timestamp: Math.round(arrival * 1000), data }));
    }
  }

  playPcm(pcm, rate = 16000) {
    const ctx = this.audioCtx;
    if (!ctx || !pcm.length) return;
    if (ctx.state === "suspended" && !this.paused) ctx.resume().catch(() => {});
    const buf = ctx.createBuffer(1, pcm.length, rate);
    buf.copyToChannel(pcm, 0);
    const node = ctx.createBufferSource();
    node.buffer = buf;
    node.connect(ctx.destination);
    // Keep audio about as far behind as the video buffer, without letting it drift away.
    const lead = Math.min(0.6, Math.max(0.08, this.jitter / 1000));
    if (this.audioNext < ctx.currentTime + 0.02 || this.audioNext > ctx.currentTime + lead + 0.4) this.audioNext = ctx.currentTime + lead;
    node.start(this.audioNext);
    this.audioNext += buf.duration;
  }

  fail(message) {
    this.failed = true;
    this.setPhase("error", message);
    this.ws?.close();
  }

  stop() {
    this.failed = false;
    this.ended = false;
    cancelAnimationFrame(this.raf);
    clearTimeout(this.retryTimer);
    if (this.ws) {
      const ws = this.ws;
      this.ws = null;
      ws.close();
    }
    try {
      this.decoder?.close();
    } catch {}
    this.decoder = null;
    this.decoderConfig = null;
    this.codec = undefined;
    this.width = this.height = undefined;
    for (const f of this.queue ?? []) f.close();
    this.queue = [];
    this.lastSrc = this.lastSrcRaw = undefined;
    this.playback = null;
    this.paused = false;
    this.setMuted(true);
    if (this.phase !== "idle") this.setPhase("idle");
  }

  /** Blank the canvas (nothing from a previous camera may linger). */
  clear() {
    this.ctx.clearRect(0, 0, this.canvas.width, this.canvas.height);
  }
}

// ------------------------------------------------------------------------------------------
// Compatible live player — fMP4 over WebSocket into Media Source Extensions.
// ------------------------------------------------------------------------------------------

export class LivePlayer {
  constructor(video) {
    this.video = video;
    this.phase = "idle";
    this.rxBytes = 0;
  }

  setPhase(p, error = null) {
    this.phase = p;
    this.error = error;
    this.onState?.();
  }

  start(sn, lens = "both", { keepRetries = false } = {}) {
    const retries = this.retries;
    this.stop();
    this.retries = keepRetries ? retries : [];
    this.sn = sn;
    this.lens = lens;
    this.liveError = null;
    this.t0 = performance.now();
    this.queue = [];
    this.sb = null;
    this.firstFrame = false;
    this.lastEnd = undefined;
    this.fragDur = undefined;
    this.firstAppendAt = 0;
    this.started = false;
    this.rxBytes = 0;
    this.hasAudio = false;
    clearTimeout(this.startTimer);
    this.video.playbackRate = 1;
    this.setPhase("connecting");

    const ws = (this.ws = new WebSocket(wsUrl(`/ws/live?sn=${enc(sn)}&lens=${enc(lens)}`)));
    ws.binaryType = "arraybuffer";
    ws.onmessage = (ev) => {
      if (this.ws !== ws) return;
      if (typeof ev.data === "string") return this.onControl(JSON.parse(ev.data));
      this.rxBytes += ev.data.byteLength;
      this.queue.push(ev.data);
      this.pump();
    };
    ws.onclose = () => {
      if (this.ws !== ws || this.failed) return;
      if (this.reconnect()) return;
      if (this.liveError) return this.fail(this.liveError); // retries used up: say why
      this.setPhase("ended", this.firstFrame ? "The stream ended." : "Couldn't connect to the camera.");
    };

    this.onPlaying = () => {
      if (this.firstFrame) return;
      this.firstFrame = true;
      this.firstFrameMs = performance.now() - this.t0;
      this.setPhase("playing");
      this.onFirstFrame?.();
    };
    this.video.addEventListener("playing", this.onPlaying);
  }

  onControl(msg) {
    if (msg.type === "init") {
      this.hasAudio = !!msg.codecs.audio;
      this.codecs = msg.codecs;
      this.setupMse(msg.codecs);
    } else if (msg.type === "error") {
      if (this.onError?.(msg)) return;
      const why = `${msg.error}${msg.stage ? ` (${msg.stage})` : ""}`;
      if (isCameraOff(msg)) return this.fail(why);
      // Anything else gets the bounded retries (the close below reconnects), as in the low-latency player.
      this.liveError = why;
      this.ws?.close();
    } else if (msg.type === "ended") {
      this.setPhase("ended", "The stream ended.");
    }
  }

  /** The stream dropped or failed: start it again, a few times a minute at most, backing off (as FramePlayer does). */
  reconnect() {
    const now = Date.now();
    this.retries = (this.retries ?? []).filter((t) => now - t < 60_000);
    if (this.retries.length >= 5) return false;
    this.retries.push(now);
    const ws = this.ws;
    this.setPhase("connecting", "Reconnecting…");
    clearTimeout(this.retryTimer);
    this.retryTimer = setTimeout(() => {
      if (this.ws === ws) this.start(this.sn, this.lens, { keepRetries: true });
    }, 800 * 2 ** Math.min(3, this.retries.length - 1));
    return true;
  }

  setupMse(codecs) {
    const MS = window.ManagedMediaSource || window.MediaSource;
    if (!MS) return this.fail("This browser has no Media Source Extensions.");
    const list = [codecs.video, codecs.audio].filter(Boolean);
    const mime = `video/mp4; codecs="${list.join(", ")}"`;
    if (!MS.isTypeSupported(mime)) {
      const videoOk = codecs.video && MS.isTypeSupported(`video/mp4; codecs="${codecs.video}"`);
      return this.fail(
        `This browser can't play ${mime}` +
          (codecs.audio && videoOk ? ` — the audio codec (${codecs.audio}) is the problem` : "") +
          (!videoOk && /^h(vc|ev)1/.test(codecs.video ?? "") ? " — H.265 needs Chrome/Edge with hardware HEVC, or Safari" : ""),
      );
    }
    const ms = (this.ms = new MS());
    this.video.disableRemotePlayback = true;
    this.video.src = URL.createObjectURL(ms);
    ms.addEventListener("sourceopen", () => {
      this.sb = ms.addSourceBuffer(mime);
      this.sb.addEventListener("updateend", () => {
        this.chaseLiveEdge();
        this.pump();
      });
      this.pump();
    });
  }

  pump() {
    const sb = this.sb;
    if (!sb || sb.updating || !this.queue.length || this.ms?.readyState !== "open") return;
    try {
      sb.appendBuffer(this.queue.shift());
    } catch (e) {
      if (e.name === "QuotaExceededError") this.trim(true);
      else this.fail(`Playback error: ${e.message}`);
    }
  }

  /**
   * A small jitter buffer. Each fragment is a whole GOP (~2 s on eufy cameras) that lands at once, and the cameras'
   * own delivery has 0.3–0.5 s hiccups. So playback runs one fragment plus a CUSHION behind the newest data: when a
   * fragment lands, the playhead should still have CUSHION seconds of the previous one left. Speed is nudged
   * (±10%) to hold that, and we only jump when we've fallen far behind.
   */
  chaseLiveEdge() {
    const CUSHION = 0.8;
    const v = this.video;
    const b = v.buffered;
    if (!b.length) return;
    const end = b.end(b.length - 1);

    // Startup: hold the first fragment for CUSHION seconds before playing.
    if (!this.firstAppendAt) this.firstAppendAt = performance.now();
    if (!this.started) {
      const wait = CUSHION * 1000 - (performance.now() - this.firstAppendAt);
      if (wait > 0) {
        clearTimeout(this.startTimer);
        this.startTimer = setTimeout(() => this.chaseLiveEdge(), wait);
        return;
      }
      this.started = true;
      v.currentTime = b.start(b.length - 1);
      v.play().catch(() => {});
    }

    if (this.lastEnd !== undefined && end - this.lastEnd > 0.2) {
      const d = end - this.lastEnd;
      this.fragDur = this.fragDur ? this.fragDur * 0.7 + d * 0.3 : d;
    }
    if (this.lastEnd === undefined || end - this.lastEnd > 0.2) {
      const frag = Math.min(Math.max(this.fragDur ?? 2, 0.3), 5);
      const target = frag + CUSHION;
      const lag = end - v.currentTime;
      if (v.currentTime < b.start(0) || lag > target + frag + 1.5) {
        v.currentTime = Math.max(b.start(b.length - 1), end - target);
        v.playbackRate = 1;
      } else {
        v.playbackRate = Math.min(1.1, Math.max(0.9, 1 + (lag - target) * 0.1));
      }
    }
    this.lastEnd = end;
    if (v.paused) v.play().catch(() => {});
    this.trim();
  }

  trim(force = false) {
    const sb = this.sb;
    const b = this.video.buffered;
    if (!sb || sb.updating || !b.length) return;
    const keepFrom = this.video.currentTime - 10;
    if (force || keepFrom - b.start(0) > 20) sb.remove(0, Math.max(0, keepFrom));
  }

  bufferMs() {
    const b = this.video.buffered;
    return b.length ? Math.max(0, Math.round((b.end(b.length - 1) - this.video.currentTime) * 1000)) : 0;
  }

  fps() {
    const q = this.video.getVideoPlaybackQuality?.();
    if (!q) return 0;
    const now = performance.now();
    const prev = this.fpsSample;
    this.fpsSample = { at: now, frames: q.totalVideoFrames };
    if (!prev || now - prev.at < 200) return this.lastFps ?? 0;
    this.lastFps = ((q.totalVideoFrames - prev.frames) * 1000) / (now - prev.at);
    return this.lastFps;
  }

  fail(message) {
    this.failed = true;
    this.setPhase("error", message);
    this.ws?.close();
  }

  stop() {
    this.failed = false;
    clearTimeout(this.startTimer);
    clearTimeout(this.retryTimer);
    if (this.ws) {
      const ws = this.ws;
      this.ws = null;
      ws.close();
    }
    if (this.onPlaying) this.video.removeEventListener("playing", this.onPlaying);
    if (this.video.getAttribute("src")) {
      URL.revokeObjectURL(this.video.src);
      this.video.removeAttribute("src");
      this.video.load();
    }
    this.ms = null;
    this.sb = null;
    if (this.phase !== "idle") this.setPhase("idle");
  }
}
