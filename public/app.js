// eufy-fix web UI — talks only to the local server (REST + two WebSockets).

const $ = (sel) => document.querySelector(sel);
const wsUrl = (p) => `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}${p}`;

let devicesBySn = new Map();

// ------------------------------------------------------------------------------------------
// API helpers
// ------------------------------------------------------------------------------------------

async function api(path, body) {
  const res = await fetch(path, body === undefined ? {} : {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || `${res.status} ${res.statusText}`);
  return data;
}

// ------------------------------------------------------------------------------------------
// Auth flow
// ------------------------------------------------------------------------------------------

let currentAuth = null;

function renderAuth(auth) {
  const prev = currentAuth?.status;
  currentAuth = auth;
  const ok = auth.status === "ok";
  $("#login-view").hidden = ok;
  $("#main-view").hidden = !ok;
  $("#logout").hidden = !ok;
  $("#who").textContent = ok ? auth.email ?? "" : "";

  $("#login-form").hidden = !["logged-out", "error", "logging-in"].includes(auth.status);
  $("#captcha-form").hidden = auth.status !== "captcha";
  $("#tfa-form").hidden = auth.status !== "2fa";
  $("#login-msg").textContent = auth.error ?? (auth.status === "logging-in" ? "Signing in…" : "");

  if (auth.status === "captcha") {
    $("#captcha-img").src = auth.image;
    $("#captcha-retry").hidden = !auth.retry;
    $("#captcha-form").answer.value = "";
    $("#captcha-form").answer.focus();
  }
  if (auth.status === "2fa") {
    $("#tfa-method").textContent = auth.method ? `via ${auth.method}` : "";
    $("#tfa-form").code.focus();
  }
  if (ok && prev !== "ok") loadDevices();
}

async function submitStep(form, path, body) {
  const btn = form.querySelector("button");
  btn.disabled = true;
  $("#login-msg").textContent = "";
  try {
    renderAuth(await api(path, body));
  } catch (e) {
    $("#login-msg").textContent = e.message;
  } finally {
    btn.disabled = false;
  }
}

$("#login-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const f = e.target;
  submitStep(f, "/api/auth/login", { email: f.email.value, password: f.password.value, country: f.country.value });
});
$("#captcha-form").addEventListener("submit", (e) => {
  e.preventDefault();
  submitStep(e.target, "/api/auth/captcha", { answer: e.target.answer.value });
});
$("#tfa-form").addEventListener("submit", (e) => {
  e.preventDefault();
  submitStep(e.target, "/api/auth/2fa", { code: e.target.code.value });
});
$("#logout").addEventListener("click", async () => {
  renderAuth(await api("/api/auth/logout", {}));
});

// ------------------------------------------------------------------------------------------
// Devices
// ------------------------------------------------------------------------------------------

async function loadDevices() {
  $("#cameras").textContent = "Loading devices…";
  $("#others").textContent = "";
  let devices;
  try {
    devices = await api("/api/devices");
  } catch (e) {
    $("#cameras").textContent = `Could not load devices: ${e.message}`;
    return;
  }
  devices.sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  devicesBySn = new Map(devices.map((d) => [d.sn, d]));

  const cams = devices.filter((d) => d.canLive || d.canSnapshot);
  const others = devices.filter((d) => !(d.canLive || d.canSnapshot));

  $("#cameras").replaceChildren(...cams.map(cameraCard));
  if (!cams.length) $("#cameras").textContent = "No cameras found on this account.";
  $("#others").replaceChildren(...others.map(deviceRow));
  for (const c of cams) loadThumb(c.sn);
}

function cameraCard(d) {
  const el = document.createElement("div");
  el.className = "cam";
  el.dataset.sn = d.sn;

  const thumb = document.createElement("div");
  thumb.className = "thumb";
  thumb.textContent = "no snapshot yet";
  thumb.title = "Open live view";
  if (d.canLive) thumb.addEventListener("click", () => openPlayer(d.sn));

  const meta = document.createElement("div");
  meta.className = "meta";
  const name = document.createElement("span");
  name.className = "name";
  name.textContent = d.name;
  const tag = document.createElement("span");
  tag.className = "tag";
  const battery = d.properties?.battery;
  tag.textContent = [d.model, typeof battery === "number" ? `🔋${battery}%` : null].filter(Boolean).join(" · ");
  const snapBtn = document.createElement("button");
  snapBtn.className = "ghost";
  snapBtn.textContent = "Snap";
  snapBtn.title = "Take a fresh snapshot (wakes the camera)";
  snapBtn.addEventListener("click", () => loadThumb(d.sn, true, snapBtn));

  meta.append(name, tag, snapBtn);
  el.append(thumb, meta);
  return el;
}

function deviceRow(d) {
  const el = document.createElement("div");
  el.className = "row";
  const name = document.createElement("span");
  name.className = "name";
  name.textContent = d.name;
  const kind = document.createElement("span");
  kind.className = "muted";
  kind.textContent = `${d.deviceClass} · ${d.model}`;
  const caps = document.createElement("span");
  caps.className = "caps";
  caps.textContent = d.error ? `error: ${d.error}` : (d.capabilities ?? []).join(", ");
  el.append(name, kind, caps);
  return el;
}

async function loadThumb(sn, live = false, btn) {
  const thumb = document.querySelector(`.cam[data-sn="${CSS.escape(sn)}"] .thumb`);
  if (!thumb) return;
  if (btn) btn.disabled = true;
  if (live) thumb.textContent = "capturing…";
  try {
    const res = await fetch(`/api/devices/${encodeURIComponent(sn)}/snapshot${live ? "?live=1" : ""}`);
    if (!res.ok) {
      const { error } = await res.json().catch(() => ({}));
      if (live || !thumb.style.backgroundImage) thumb.textContent = error || "no snapshot";
      return;
    }
    const url = URL.createObjectURL(await res.blob());
    const prev = thumb.dataset.objUrl;
    thumb.style.backgroundImage = `url("${url}")`;
    thumb.dataset.objUrl = url;
    thumb.textContent = "";
    if (prev) URL.revokeObjectURL(prev);
  } finally {
    if (btn) btn.disabled = false;
  }
}

$("#refresh").addEventListener("click", loadDevices);

// ------------------------------------------------------------------------------------------
// Events WebSocket
// ------------------------------------------------------------------------------------------

function connectEvents() {
  const ws = new WebSocket(wsUrl("/ws/events"));
  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.type === "auth") renderAuth(msg.auth);
    else if (msg.type === "push") setPill($("#push-status"), msg.up);
    else if (msg.type === "event") onDeviceEvent(msg);
    else if (msg.type === "rawParam") console.debug("[rawParam]", msg.sn, msg.id, msg.from, "→", msg.to);
  };
  ws.onclose = () => setTimeout(connectEvents, 2000);
}

function setPill(el, up) {
  el.classList.toggle("up", up);
  el.classList.toggle("down", !up);
}

function onDeviceEvent({ ts, event }) {
  const sn = event.deviceSn ?? event.sn;
  const dev = devicesBySn.get(sn);
  const li = document.createElement("li");
  const time = document.createElement("time");
  time.textContent = new Date(ts).toLocaleTimeString();
  li.append(time, `${event.eventName}${dev ? ` — ${dev.name}` : sn ? ` — ${sn}` : ""}`);
  li.title = JSON.stringify(event, null, 1);
  const list = $("#events");
  list.prepend(li);
  while (list.children.length > 200) list.lastChild.remove();

  // A motion/doorbell push usually carries a fresh thumbnail — refresh the card and flash it.
  const card = sn && document.querySelector(`.cam[data-sn="${CSS.escape(sn)}"]`);
  if (card && /motion|person|doorbell|ring|pet|vehicle|face/i.test(event.eventName)) {
    card.classList.add("flash");
    setTimeout(() => card.classList.remove("flash"), 4000);
    setTimeout(() => loadThumb(sn), 1500);
  }
}

// ------------------------------------------------------------------------------------------
// Live player — fMP4 over WebSocket into Media Source Extensions
// ------------------------------------------------------------------------------------------

class LivePlayer {
  constructor(video, onStatus) {
    this.video = video;
    this.onStatus = onStatus;
  }

  start(sn) {
    this.stop();
    this.t0 = performance.now();
    this.queue = [];
    this.sb = null;
    this.firstFrame = false;
    this.lastEnd = undefined;
    this.fragDur = undefined;
    this.firstAppendAt = 0;
    this.started = false;
    clearTimeout(this.startTimer);
    this.video.playbackRate = 1;
    this.onStatus("connecting to camera…");

    const ws = (this.ws = new WebSocket(wsUrl(`/ws/live?sn=${encodeURIComponent(sn)}`)));
    ws.binaryType = "arraybuffer";
    ws.onmessage = (ev) => {
      if (typeof ev.data === "string") return this.onControl(JSON.parse(ev.data));
      this.queue.push(ev.data);
      this.pump();
    };
    ws.onclose = () => {
      if (this.ws === ws && !this.failed) this.onStatus(this.firstFrame ? "stream ended" : "connection closed");
    };

    this.onPlaying = () => {
      if (this.firstFrame) return;
      this.firstFrame = true;
      this.onStatus(`live · first frame in ${((performance.now() - this.t0) / 1000).toFixed(1)}s`);
    };
    this.video.addEventListener("playing", this.onPlaying);
  }

  onControl(msg) {
    if (msg.type === "init") {
      if (!msg.codecs.audio) $("#player-unmute").hidden = true;
      this.onStatus(`buffering… (${[msg.codecs.video, msg.codecs.audio].filter(Boolean).join(", ")})`);
      this.setupMse(msg.codecs);
    } else if (msg.type === "error") {
      this.fail(`camera error: ${msg.error}${msg.stage ? ` (${msg.stage})` : ""}`);
    } else if (msg.type === "ended") {
      this.onStatus("stream ended");
    }
  }

  setupMse(codecs) {
    const MS = window.ManagedMediaSource || window.MediaSource;
    if (!MS) return this.fail("this browser has no Media Source Extensions");
    const list = [codecs.video, codecs.audio].filter(Boolean);
    const mime = `video/mp4; codecs="${list.join(", ")}"`;
    if (!MS.isTypeSupported(mime)) {
      const videoOk = codecs.video && MS.isTypeSupported(`video/mp4; codecs="${codecs.video}"`);
      return this.fail(
        `browser can't play ${mime}` +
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
      else this.fail(`playback error: ${e.message}`);
    }
  }

  /**
   * A small jitter buffer. Each fragment is a whole GOP (~2 s on eufy cameras) that lands at once,
   * and the cameras' own delivery has 0.3–0.5 s hiccups. So playback runs one fragment plus a
   * CUSHION behind the newest data: when a fragment lands, the playhead should still have CUSHION
   * seconds of the previous one left. Speed is nudged (±10%) to hold that, and we only jump when
   * we've fallen far behind.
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

  fail(message) {
    this.failed = true;
    this.onStatus(message);
    this.ws?.close();
  }

  stop() {
    this.failed = false;
    clearTimeout(this.startTimer);
    if (this.ws) {
      const ws = this.ws;
      this.ws = null;
      ws.close();
    }
    if (this.onPlaying) this.video.removeEventListener("playing", this.onPlaying);
    if (this.video.src) {
      URL.revokeObjectURL(this.video.src);
      this.video.removeAttribute("src");
      this.video.load();
    }
    this.ms = null;
    this.sb = null;
  }
}

// ------------------------------------------------------------------------------------------
// Low-latency player — every access unit over WebSocket → WebCodecs VideoDecoder → canvas.
//
// Frames are paced by the camera's own clock (sourceTimestamp, ms) through an adaptive jitter
// buffer: each frame is shown at  source time + fastest-seen transit + jitter allowance, where the
// allowance follows the recent 95th-percentile lateness. A clean link plays ~100 ms behind; a
// hiccupy one (S4 on MultiBridge) widens it just enough to hide the gaps, then shrinks back.
// ------------------------------------------------------------------------------------------

const VIDEO_CODECS = {
  h265: ["hev1.1.6.L153.B0", "hvc1.1.6.L153.B0", "hev1.1.6.L153.90", "hev1.2.4.L153.B0"],
  h264: ["avc1.640033", "avc1.4d0033", "avc1.42e033"],
};

async function pickDecoderConfig(codec) {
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
    let a = i ^ 0x55;
    let t2 = (a & 0x0f) << 4;
    const seg = (a & 0x70) >> 4;
    if (seg === 0) t2 += 8;
    else if (seg === 1) t2 += 0x108;
    else t2 = (t2 + 0x108) << (seg - 1);
    t[i] = (a & 0x80 ? t2 : -t2) / 32768;
  }
  return t;
})();

class FramePlayer {
  constructor(canvas, onStatus) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.view = "both"; // "both" | "wide" (top sensor) | "ptz" (bottom sensor)
    this.onStatus = onStatus;
  }

  /** `playback: {t}` streams the HomeBase's 24/7 recording from unix second `t` instead of live. */
  start(sn, { playback = null } = {}) {
    this.stop();
    this.playback = playback;
    this.position = null; // recorded time (epoch ms) of the frame on screen, in playback
    this.paused = false;
    this.t0 = performance.now();
    this.queue = []; // decoded VideoFrames waiting for their display time
    this.recvBySrc = new Map(); // source ts → server receive time (for the delay readout)
    this.base = null; // fastest seen (arrival − source), ms
    this.lateness = []; // recent (arrival − source − base), ms
    this.jitter = 150; // current allowance, ms
    this.needKey = true;
    this.firstShown = false;
    this.stats = { shown: 0, dropped: 0, delays: [] };
    this.onStatus(playback ? "asking the HomeBase for footage…" : "connecting to camera…");

    const path = playback
      ? `/ws/playback?sn=${encodeURIComponent(sn)}&t=${Math.floor(playback.t)}`
      : `/ws/live?mode=frames&sn=${encodeURIComponent(sn)}`;
    const ws = (this.ws = new WebSocket(wsUrl(path)));
    ws.binaryType = "arraybuffer";
    ws.onmessage = (ev) => (typeof ev.data === "string" ? this.onControl(JSON.parse(ev.data)) : this.onMedia(ev.data));
    ws.onclose = () => {
      if (this.ws === ws && !this.failed) this.onStatus(this.firstShown ? "stream ended" : "connection closed");
    };
    const loop = () => {
      if (this.ws !== ws) return;
      this.render();
      this.raf = requestAnimationFrame(loop);
    };
    this.raf = requestAnimationFrame(loop);
    this.statusTimer = setInterval(() => this.updateStatus(), 1000);
  }

  async onControl(msg) {
    if (msg.type === "config") {
      if (!msg.width || !msg.height) return; // geometry not stated yet; the next announcement will
      if (msg.codec !== this.codec || !this.decoder || this.decoder.state === "closed") {
        this.codec = msg.codec;
        const cfg = await pickDecoderConfig(msg.codec);
        if (!cfg) return this.fail(`this browser can't decode ${msg.codec} with WebCodecs`);
        this.decoderConfig = cfg;
        this.makeDecoder();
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
      this.fail(`camera error: ${msg.error}${msg.stage ? ` (${msg.stage})` : ""}`);
    } else if (msg.type === "ended") {
      this.ended = true;
      this.onStatus(this.playback ? "end of the recording" : "stream ended");
      this.onEnded?.();
    }
  }

  /** Playback only: hold the picture (the server stops releasing frames) and carry on later. */
  pause() {
    if (!this.playback || this.paused) return;
    this.paused = true;
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify({ type: "pause" }));
    this.audioCtx?.suspend();
    this.updateStatus();
  }

  resume() {
    if (!this.playback || !this.paused) return;
    this.paused = false;
    this.base = null; // arrival vs. recorded clock restarts after the pause
    this.lateness = [];
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify({ type: "resume" }));
    this.audioCtx?.resume();
    this.audioNext = 0;
    this.updateStatus();
  }

  makeDecoder() {
    try {
      this.decoder?.close();
    } catch {}
    this.decoder = new VideoDecoder({
      output: (frame) => this.onDecoded(frame),
      error: (e) => {
        console.warn("[eufy-fix] decoder error, resyncing at next keyframe", e);
        this.makeDecoder();
      },
    });
    this.decoder.configure(this.decoderConfig);
    this.needKey = true;
  }

  onMedia(buf) {
    const dv = new DataView(buf);
    const kind = dv.getUint8(0);
    const arrival = performance.now();
    if (kind === 2) return this.onAudio(dv.getUint8(2), new Uint8Array(buf, 16), arrival);
    if (kind !== 1 || !this.decoder || this.decoder.state !== "configured") return;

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
    if (this.decoder.decodeQueueSize > 30 && !key) return;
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
    if (this.paused || !this.queue.length || this.base === null) return;
    // Allowance follows the 95th percentile of recent lateness, eased so it doesn't twitch.
    if (this.lateness.length > 10) {
      const s = [...this.lateness].sort((a, b) => a - b);
      const target = Math.min(1500, Math.max(60, s[Math.floor(s.length * 0.95)] + 30));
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
    const half = this.view !== "both" && fh > fw * 0.9;
    const sy = half && this.view === "ptz" ? Math.round(fh / 2) : 0;
    const h = half ? Math.round(fh / 2) : fh;
    const w = fw;
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    this.ctx.drawImage(show, 0, sy, w, h, 0, 0, w, h);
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
    this.stats.shown++;
    show.close();

    if (!this.firstShown) {
      this.firstShown = true;
      this.firstFrameMs = performance.now() - this.t0;
    }
  }

  updateStatus() {
    if (!this.firstShown || this.failed || this.ended) return;
    if (this.playback) {
      return this.onStatus(`24/7 · first frame ${(this.firstFrameMs / 1000).toFixed(1)}s${this.paused ? " · paused" : ""}${this.audioCtx ? " · 🔊" : ""}`);
    }
    const d = this.stats.delays;
    const avg = d.length ? Math.round(d.reduce((a, b) => a + b, 0) / d.length) : 0;
    this.onStatus(
      `live · first frame ${(this.firstFrameMs / 1000).toFixed(1)}s · ${avg} ms behind the HomeBase · buffer ${Math.round(this.jitter)} ms` +
        (this.audioCtx ? " · 🔊" : ""),
    );
  }

  // --- audio (only decoded once the viewer unmutes) ----------------------------------------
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
    this.audioCtx = new AudioContext({ sampleRate: 16000, latencyHint: "interactive" });
    this.audioNext = 0;
  }

  onAudio(codecId, data, arrival) {
    if (!this.audioCtx) return;
    if (codecId === 1) return this.playPcm(Float32Array.from(data, (b) => ALAW[b]));
    if (codecId !== 0) return; // aac-eld: not handled yet
    if (!this.audioDecoder) {
      this.audioDecoder = new AudioDecoder({
        output: (ad) => {
          const pcm = new Float32Array(ad.numberOfFrames);
          ad.copyTo(pcm, { planeIndex: 0, format: "f32-planar" });
          this.playPcm(pcm, ad.sampleRate);
          ad.close();
        },
        error: (e) => console.warn("[eufy-fix] audio decoder error", e),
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
    this.onStatus(message);
    this.ws?.close();
  }

  stop() {
    this.failed = false;
    this.ended = false;
    cancelAnimationFrame(this.raf);
    clearInterval(this.statusTimer);
    if (this.ws) {
      const ws = this.ws;
      this.ws = null;
      ws.close();
    }
    try {
      this.decoder?.close();
    } catch {}
    this.decoder = null;
    this.codec = undefined;
    this.width = this.height = undefined;
    for (const f of this.queue ?? []) f.close();
    this.queue = [];
    this.lastSrc = this.lastSrcRaw = undefined;
    this.setMuted(true);
  }
}

// ------------------------------------------------------------------------------------------
// Player overlay
// ------------------------------------------------------------------------------------------

const lowLatencySupported = "VideoDecoder" in window && "EncodedVideoChunk" in window;
const mseStatus = (s) => ($("#player-status").textContent = s);
const mse = new LivePlayer($("#player-video"), mseStatus);
const frames = lowLatencySupported ? new FramePlayer($("#player-canvas"), mseStatus) : null;

let mode = "low-latency";
try {
  mode = localStorage.getItem("eufy-fix.mode") || mode;
} catch {}
if (!lowLatencySupported) mode = "compatible";
let currentSn = null;
let muted = true;

function openPlayer(sn) {
  const d = devicesBySn.get(sn);
  currentSn = sn;
  $("#player-title").textContent = d?.name ?? sn;
  $("#player").hidden = false;
  $("#player-mode").value = mode;
  $("#player-mode").disabled = !lowLatencySupported;
  muted = true;
  $("#player-unmute").textContent = "Unmute";
  $("#player-unmute").hidden = false;
  startCurrent();
  pb.open(sn);
  ptz.open(sn, d);
}

function startCurrent() {
  mse.stop();
  frames?.stop();
  const ll = mode === "low-latency";
  $("#player-video").hidden = ll;
  $("#player-canvas").hidden = !ll;
  if (ll) frames.start(currentSn);
  else {
    $("#player-video").muted = true;
    mse.start(currentSn);
  }
}

function closePlayer() {
  mse.stop();
  frames?.stop();
  currentSn = null;
  $("#player").hidden = true;
  ptz.close();
  pb.close();
}

$("#player-mode").addEventListener("change", (e) => {
  mode = e.target.value;
  try {
    localStorage.setItem("eufy-fix.mode", mode);
  } catch {}
  muted = true;
  $("#player-unmute").textContent = "Unmute";
  $("#player-unmute").hidden = false;
  startCurrent();
});

$("#player-close").addEventListener("click", closePlayer);
$("#player").addEventListener("click", (e) => {
  if (e.target === $("#player")) closePlayer();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !$("#player").hidden) closePlayer();
});
$("#player-unmute").addEventListener("click", () => {
  muted = !muted;
  $("#player-unmute").textContent = muted ? "Unmute" : "Mute";
  if (mode === "low-latency") frames.setMuted(muted);
  else $("#player-video").muted = muted;
});

// ------------------------------------------------------------------------------------------
// Pan/tilt/zoom controls + lens view (dual-lens cameras like the S4)
// ------------------------------------------------------------------------------------------

const VIEW_BOX = { both: "none", wide: "inset(0 0 50% 0)", ptz: "inset(50% 0 0 0)" };
let playerTab = "live"; // "live" | "playback"

const ptz = {
  sn: null,
  presets: [],
  repeat: null,
  armedDelete: null,
  lockUntil: 0,

  async open(sn, d) {
    this.sn = sn;
    const has = d?.capabilities?.includes("ptz");
    this.has = has;
    $("#ptz").hidden = !has;
    $("#player-view").hidden = !has;
    this.setView(has ? this.savedView(sn) : "both");
    if (!has) return;
    this.msg("");
    $("#ptz-zoom").value = 1;
    $("#ptz-zoom-val").textContent = "1×";
    $("#ptz-preset-list").innerHTML = '<span class="muted">Loading presets…</span>';
    try {
      const s = await api(`/api/devices/${sn}/ptz`);
      if (this.sn !== sn) return;
      $("#ptz-zoom").closest(".ptz-col").querySelector(".ptz-row").hidden = !s.zoom;
      this.markSpeed(s.speed);
      this.aimOk = !!s.aim;
      this.renderDual(s);
      aim.update();
      this.presets = s.presets ?? [];
      this.renderPresets();
    } catch (e) {
      this.msg(`PTZ unavailable: ${e.message}`);
    }
  },

  close() {
    this.stopRepeat();
    this.sn = null;
    this.aimOk = false;
    aim.update();
  },

  msg(text) {
    $("#ptz-msg").textContent = text;
  },

  async act(body, label) {
    if (!this.sn) return;
    // The S4 applies a preset save a few seconds late: moving before then saves the NEW position.
    const moves = body.op === "move" || body.op === "aim" || (body.op === "preset" && body.verb !== "delete");
    if (moves && Date.now() < this.lockUntil) {
      this.msg(`Hold still: the camera is ${this.lockReason ?? "busy"} (${Math.ceil((this.lockUntil - Date.now()) / 1000)} s)…`);
      throw new Error("locked");
    }
    try {
      await api(`/api/devices/${this.sn}/ptz`, body);
      if (label) this.msg(label);
    } catch (e) {
      this.msg(e.message);
      throw e;
    }
  },

  // Step size shrinks with zoom (the camera divides its turn by it); `fine` makes it a third of that.
  move(dir, fine = false) {
    const zoom = Math.max(1, Number($("#ptz-zoom").value) || 1) * (fine ? 3 : 1);
    if (this.moving) return; // never queue steps behind an unanswered one
    this.moving = true;
    return this.act({ op: "move", dir, zoom })
      .catch(() => this.stopRepeat())
      .finally(() => (this.moving = false));
  },

  // One step per press; holding repeats. Each step is a sizeable turn, so the repeat is slow.
  startRepeat(dir, btn, fine) {
    this.stopRepeat();
    btn.classList.add("busy");
    this.move(dir, fine);
    this.repeat = { btn, timer: setInterval(() => this.move(dir, fine), 900) };
  },
  stopRepeat() {
    if (!this.repeat) return;
    clearInterval(this.repeat.timer);
    this.repeat.btn.classList.remove("busy");
    this.repeat = null;
  },

  setZoom(v) {
    v = Math.max(1, Math.min(8, Math.round(v)));
    $("#ptz-zoom").value = v;
    $("#ptz-zoom-val").textContent = `${v}×`;
    clearTimeout(this.zoomTimer);
    this.zoomTimer = setTimeout(() => this.act({ op: "zoom", value: v }).catch(() => {}), 150);
  },

  markSpeed(v) {
    for (const b of document.querySelectorAll("#ptz-speed button")) b.classList.toggle("on", Number(b.dataset.speed) === v);
  },

  homeId() {
    return (this.presets.find((p) => p.enable && p.isdefault) ?? this.presets.find((p) => p.enable))?.id;
  },

  async goto(p) {
    await this.act({ op: "preset", verb: "preview", id: p.id }, `Moving to preset ${p.id + 1}…`).catch(() => {});
    const z = Number(p.zoom) || 1;
    $("#ptz-zoom").value = z;
    $("#ptz-zoom-val").textContent = `${z}×`;
  },

  async refreshPresets(delayMs = 0) {
    const sn = this.sn;
    if (delayMs) await new Promise((r) => setTimeout(r, delayMs));
    if (this.sn !== sn) return;
    try {
      this.presets = (await api(`/api/devices/${sn}/ptz`)).presets ?? [];
      if (this.sn === sn) this.renderPresets();
    } catch (e) {
      this.msg(e.message);
    }
  },

  renderPresets() {
    const list = $("#ptz-preset-list");
    list.innerHTML = "";
    const saved = this.presets.filter((p) => p.enable);
    if (!saved.length) list.innerHTML = '<span class="muted">No presets yet. Aim the camera, then “Save current view”.</span>';
    $("#ptz-save").disabled = !this.presets.some((p) => !p.enable);
    const bust = Date.now();
    for (const p of saved) {
      const el = document.createElement("div");
      el.className = "preset";
      const shot = document.createElement("button");
      shot.className = "shot dual";
      shot.title = `Go to preset ${p.id + 1}`;
      shot.style.backgroundImage = `url(/api/devices/${this.sn}/ptz/preset/${p.id}/image?t=${bust})`;
      shot.addEventListener("click", () => this.goto(p));
      const bar = document.createElement("div");
      bar.className = "bar";
      const n = document.createElement("span");
      n.className = "n";
      n.textContent = `#${p.id + 1}`;
      bar.append(n);
      if (p.isdefault) {
        const tag = document.createElement("span");
        tag.className = "home-tag";
        tag.textContent = "home";
        bar.append(tag);
      } else {
        const home = document.createElement("button");
        home.className = "ghost";
        home.textContent = "Set home";
        home.title = "Make this the home position";
        home.addEventListener("click", () => this.setHome(p));
        bar.append(home);
      }
      const del = document.createElement("button");
      del.className = "ghost";
      del.textContent = "✕";
      del.title = "Delete preset";
      del.addEventListener("click", () => this.remove(p, del));
      bar.append(del);
      el.append(shot, bar);
      list.append(el);
    }
  },

  async save() {
    const slot = this.presets.find((p) => !p.enable);
    if (!slot) return this.msg("All preset slots are full; delete one first.");
    try {
      await this.act({ op: "preset", verb: "save", id: slot.id });
    } catch {
      return;
    }
    this.lockUntil = Date.now() + 10_000;
    this.lockReason = "still storing the preset";
    this.msg(`Saving as preset ${slot.id + 1}; hold still for 10 s…`);
    setTimeout(() => this.sn && this.msg(`Saved preset ${slot.id + 1}.`), 10_000);
    this.refreshPresets(12_000);
  },

  // The camera sets "home" to the preset it is parked on, so park there first.
  async setHome(p) {
    try {
      await this.act({ op: "preset", verb: "preview", id: p.id }, `Moving to preset ${p.id + 1} to make it home…`);
      await new Promise((r) => setTimeout(r, 4000));
      await this.act({ op: "preset", verb: "setDefault", id: p.id }, `Preset ${p.id + 1} is now home.`);
      this.refreshPresets(1500);
    } catch {}
  },

  // Two clicks to delete (no browser confirm dialog).
  async remove(p, btn) {
    if (this.armedDelete !== p.id) {
      this.armedDelete = p.id;
      btn.textContent = "Delete?";
      setTimeout(() => {
        if (this.armedDelete === p.id) {
          this.armedDelete = null;
          btn.textContent = "✕";
        }
      }, 3000);
      return;
    }
    this.armedDelete = null;
    await this.act({ op: "preset", verb: "delete", id: p.id }, `Deleted preset ${p.id + 1}.`).catch(() => {});
    this.refreshPresets(1500);
  },

  savedView(sn) {
    try {
      return localStorage.getItem(`eufy-fix.view.${sn}`) || "both";
    } catch {
      return "both";
    }
  },
  setView(v) {
    if (!VIEW_BOX[v]) v = "both";
    $("#player-view").value = v;
    if (frames) frames.view = v;
    $("#player-video").style.objectViewBox = VIEW_BOX[v];
    $("#pb-video").style.objectViewBox = VIEW_BOX[v];
    aim.update();
    if (this.sn) {
      try {
        localStorage.setItem(`eufy-fix.view.${this.sn}`, v);
      } catch {}
    }
  },
};

// Bullseye ("go anywhere"): a target on the wide (bullet) lens. Drag it, or click the wide view, and
// the PTZ turns to that spot. Coordinates sent are 0..1 of the wide image.
const aim = {
  pos: { x: 0.5, y: 0.5 },
  dragging: false,

  media() {
    return mode === "low-latency" ? $("#player-canvas") : $("#player-video");
  },

  // The wide lens's on-screen rectangle, relative to the stage, or null when it isn't on screen.
  wideRect() {
    const el = this.media();
    const view = $("#player-view").value;
    if (view === "ptz" || el.hidden) return null;
    let iw, ih;
    if (el.tagName === "CANVAS") {
      iw = el.width;
      ih = el.height; // already cropped to the chosen lens
    } else {
      iw = el.videoWidth;
      ih = el.videoHeight / (view === "both" ? 1 : 2);
    }
    if (!iw || !ih) return null;
    const dual = view !== "both" || ih > iw * 0.9; // stacked frame (both lenses)
    if (!dual) return null;
    const r = el.getBoundingClientRect();
    const s = $("#stage").getBoundingClientRect();
    const scale = Math.min(r.width / iw, r.height / ih); // object-fit: contain
    const w = iw * scale;
    const h = ih * scale;
    const left = r.left - s.left + (r.width - w) / 2;
    const top = r.top - s.top + (r.height - h) / 2;
    return view === "both" ? { left, top, width: w, height: h / 2 } : { left, top, width: w, height: h };
  },

  update() {
    const el = $("#aim");
    const rect = ptz.aimOk && ptz.sn && playerTab === "live" ? this.wideRect() : null;
    el.hidden = !rect;
    $("#stage").classList.toggle("aiming", !!rect);
    if (!rect) return;
    el.style.left = `${rect.left + this.pos.x * rect.width}px`;
    el.style.top = `${rect.top + this.pos.y * rect.height}px`;
  },

  // Client coordinates → 0..1 in the wide image; null when outside it.
  toWide(clientX, clientY, clamp) {
    const rect = this.wideRect();
    if (!rect) return null;
    const s = $("#stage").getBoundingClientRect();
    let x = (clientX - s.left - rect.left) / rect.width;
    let y = (clientY - s.top - rect.top) / rect.height;
    if (clamp) {
      x = Math.min(1, Math.max(0, x));
      y = Math.min(1, Math.max(0, y));
    } else if (x < 0 || x > 1 || y < 0 || y > 1) return null;
    return { x, y };
  },

  async go() {
    const { x, y } = this.pos;
    const el = $("#aim");
    el.classList.remove("sent");
    void el.offsetWidth; // restart the pulse
    el.classList.add("sent");
    await ptz.act({ op: "aim", x, y }, `Aiming the PTZ at ${Math.round(x * 100)}%, ${Math.round(y * 100)}% of the wide view…`).catch(() => {});
  },
};

$("#aim").addEventListener("pointerdown", (e) => {
  e.preventDefault();
  e.stopPropagation();
  aim.dragging = true;
  $("#aim").classList.add("dragging");
  $("#aim").setPointerCapture(e.pointerId);
});
$("#aim").addEventListener("pointermove", (e) => {
  if (!aim.dragging) return;
  const p = aim.toWide(e.clientX, e.clientY, true);
  if (p) {
    aim.pos = p;
    aim.update();
  }
});
const endAimDrag = (e) => {
  if (!aim.dragging) return;
  aim.dragging = false;
  $("#aim").classList.remove("dragging");
  if (e.type === "pointerup") aim.go();
};
$("#aim").addEventListener("pointerup", endAimDrag);
$("#aim").addEventListener("pointercancel", endAimDrag);
// Clicking the wide lens moves the bullseye there and aims.
$("#stage").addEventListener("click", (e) => {
  if (e.target === $("#aim") || !$("#stage").classList.contains("aiming")) return;
  const p = aim.toWide(e.clientX, e.clientY, false);
  if (!p) return;
  aim.pos = p;
  aim.update();
  aim.go();
});
new ResizeObserver(() => aim.update()).observe($("#stage"));
setInterval(() => !$("#player").hidden && !aim.dragging && aim.update(), 1000); // frame size changes

// Fullscreen the stage (not just the video) so the bullseye comes along.
$("#player-full").addEventListener("click", () => $("#stage").requestFullscreen?.());
document.addEventListener("fullscreenchange", () => setTimeout(() => aim.update(), 50));

for (const btn of document.querySelectorAll("#ptz [data-dir]")) {
  btn.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    ptz.startRepeat(btn.dataset.dir, btn, e.shiftKey);
  });
  for (const ev of ["pointerup", "pointerleave", "pointercancel"]) btn.addEventListener(ev, () => ptz.stopRepeat());
}
$("#ptz-home").addEventListener("click", () => {
  const id = ptz.homeId();
  if (id !== undefined) ptz.goto(ptz.presets.find((p) => p.id === id));
  else ptz.msg("No home preset saved.");
});
$("#ptz-zoom").addEventListener("input", (e) => ptz.setZoom(Number(e.target.value)));
$("#ptz-zoom-in").addEventListener("click", () => ptz.setZoom(Number($("#ptz-zoom").value) + 1));
$("#ptz-zoom-out").addEventListener("click", () => ptz.setZoom(Number($("#ptz-zoom").value) - 1));
for (const b of document.querySelectorAll("#ptz-speed button")) {
  b.addEventListener("click", () =>
    ptz.act({ op: "speed", value: Number(b.dataset.speed) }, `Turn speed: ${b.textContent}.`).then(() => ptz.markSpeed(Number(b.dataset.speed)), () => {}),
  );
}
$("#ptz-save").addEventListener("click", () => ptz.save());

// Auto-tracking / bullet→PTZ linkage switches and pan/tilt calibration (dual-lens cameras).
ptz.renderDual = function (s) {
  const has = !!(s.tracking && s.linkage);
  $("#ptz-dual").hidden = !has;
  if (!has) return;
  for (const name of ["tracking", "linkage"]) {
    const box = $(`#ptz-${name}`);
    box.checked = !!s[name].value;
    box.disabled = false;
    box.closest(".switch").dataset.source = s[name].source;
    box.closest(".switch").title = box.closest(".switch").title.replace(/ \(.*\)$/, "") + (s[name].source === "default" ? " (showing eufy's default; the camera doesn't report it)" : "");
  }
};
for (const name of ["tracking", "linkage"]) {
  const box = $(`#ptz-${name}`);
  box.addEventListener("change", async () => {
    const value = box.checked;
    box.disabled = true;
    const label = name === "tracking" ? "Auto-tracking" : "Bullet → PTZ linkage";
    try {
      const s = await api(`/api/devices/${ptz.sn}/ptz`, { op: name, value });
      ptz.renderDual(s);
      ptz.msg(`${label} ${value ? "on" : "off"}.`);
    } catch (e) {
      box.checked = !value;
      box.disabled = false;
      ptz.msg(`${label}: ${e.message}`);
    }
  });
}
// Two clicks (no browser dialog); the camera sweeps for up to a minute and moves are blocked meanwhile.
let calibrateArmed = null;
$("#ptz-calibrate").addEventListener("click", async () => {
  const btn = $("#ptz-calibrate");
  if (!calibrateArmed) {
    btn.textContent = "Click again to calibrate";
    calibrateArmed = setTimeout(() => {
      calibrateArmed = null;
      btn.textContent = "Calibrate pan/tilt";
    }, 4000);
    return;
  }
  clearTimeout(calibrateArmed);
  calibrateArmed = null;
  btn.disabled = true;
  btn.textContent = "Calibrating…";
  ptz.lockUntil = Date.now() + 75_000;
  ptz.lockReason = "calibrating";
  ptz.msg("Calibrating: the camera sweeps its motors for up to a minute…");
  try {
    const r = await api(`/api/devices/${ptz.sn}/ptz`, { op: "calibrate" });
    ptz.msg(r.calibrated ? `Calibration done (${Math.round(r.ms / 1000)} s).` : `Calibration finished with code ${r.errorInfo}.`);
  } catch (e) {
    ptz.msg(`Calibration: ${e.message}`);
  } finally {
    ptz.lockUntil = 0;
    btn.disabled = false;
    btn.textContent = "Calibrate pan/tilt";
  }
});
$("#player-view").addEventListener("change", (e) => ptz.setView(e.target.value));

const KEY_DIRS = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };
document.addEventListener("keydown", (e) => {
  if ($("#player").hidden || $("#ptz").hidden || e.repeat) return;
  if (e.target.closest?.("input, select, textarea")) return;
  if (KEY_DIRS[e.key]) {
    e.preventDefault();
    ptz.move(KEY_DIRS[e.key], e.shiftKey);
  } else if (e.key === "+" || e.key === "=") ptz.setZoom(Number($("#ptz-zoom").value) + 1);
  else if (e.key === "-") ptz.setZoom(Number($("#ptz-zoom").value) - 1);
  else if (e.key.toLowerCase() === "h") $("#ptz-home").click();
});

// ------------------------------------------------------------------------------------------
// Playback: a day's event recordings on a zoomable 24 h timeline, played from the HomeBase
// ------------------------------------------------------------------------------------------

const DAY = 86400;
const pad2 = (n) => String(n).padStart(2, "0");
const hms = (s, secs = true) => `${pad2(Math.floor(s / 3600))}:${pad2(Math.floor((s % 3600) / 60))}${secs ? `:${pad2(Math.floor(s % 60))}` : ""}`;
const clock = (ms) => {
  const d = new Date(ms);
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
};
const isoDay = (d) => `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;

const pb = {
  sn: null,
  day: null, // "YYYY-MM-DD"
  events: [],
  ranges: [], // 24/7 footage on this day, [startSec, endSec] of day
  current: null, // event being played
  cont: null, // 24/7 playback: {t (unix s it started at), pos (epoch ms on screen)}
  view: [0, DAY], // visible window, seconds of day
  pan: null,
  loadSeq: 0,

  open(sn) {
    this.sn = sn;
    this.current = null;
    this.events = [];
    setTab("live");
  },

  close() {
    this.sn = null;
    this.stopVideo();
  },

  msg(t) {
    $("#pb-msg").textContent = t;
  },

  stopVideo() {
    this.stopClip();
    this.stopCont();
  },

  stopClip() {
    const v = $("#pb-video");
    v.pause();
    v.removeAttribute("src");
    v.load();
  },

  stopCont() {
    if (!this.cont) return;
    this.cont = null;
    frames.onPosition = frames.onEnded = null;
    frames.stop();
    $("#player-canvas").hidden = true;
    $("#player-status").textContent = "";
    $("#pb-cc").hidden = true;
    if (playerTab === "playback") $("#pb-video").hidden = false;
  },

  dayStart() {
    return new Date(`${this.day}T00:00:00`).getTime() / 1000;
  },

  covered(sec) {
    return this.ranges.some(([a, b]) => sec >= a && sec < b);
  },

  async loadRanges(sn, day, seq) {
    const from = this.dayStart();
    const to = Math.min(from + DAY, Math.floor(Date.now() / 1000));
    if (to <= from) return;
    try {
      const r = await api(`/api/devices/${sn}/continuous?from=${from}&to=${to}`);
      if (seq !== this.loadSeq || sn !== this.sn || day !== this.day) return;
      this.ranges = r.ranges.map((x) => [Math.max(0, x.start - from), Math.min(DAY, x.end - from)]).filter(([a, b]) => b > a);
      this.render();
      this.updateCount();
      if (this.ranges.length && !this.events.length) this.msg("");
    } catch {} // no 24/7 on this camera (or the HomeBase didn't answer): events only
  },

  updateCount() {
    const n = this.events.length;
    const cov = this.ranges.reduce((t, [a, b]) => t + b - a, 0);
    $("#pb-count").textContent =
      `${n} recording${n === 1 ? "" : "s"}` + (cov ? ` · 24/7 ${cov >= 3600 ? `${(cov / 3600).toFixed(1)} h` : `${Math.round(cov / 60)} min`}` : "");
  },

  async show() {
    if (!this.day) this.day = isoDay(new Date());
    $("#pb-date").value = this.day;
    $("#pb-date").max = isoDay(new Date());
    await this.loadDay();
  },

  async loadDay() {
    const sn = this.sn;
    const day = this.day;
    const seq = ++this.loadSeq;
    $("#pb-count").textContent = "loading…";
    this.msg("");
    this.ranges = [];
    this.loadRanges(sn, day, seq);
    try {
      const r = await api(`/api/devices/${sn}/events?date=${day.replaceAll("-", "")}`);
      if (seq !== this.loadSeq || sn !== this.sn) return;
      this.events = r.events;
      this.updateCount();
      // Frame the day's recordings (with an hour of margin), or the whole day when there are none.
      if (r.events.length) {
        const a = Math.max(0, r.events[0].startSec - 3600);
        const b = Math.min(DAY, r.events.at(-1).endSec + 3600);
        this.view = [a, Math.max(b, a + 3 * 3600)];
      } else this.view = [0, DAY];
      if (!r.events.length && !this.ranges.length) this.msg("No event recordings for this camera on this day.");
      this.render();
      this.renderList();
    } catch (e) {
      if (seq === this.loadSeq) {
        $("#pb-count").textContent = "";
        this.msg(`Couldn't load recordings: ${e.message}`);
      }
    }
  },

  // ---- timeline -------------------------------------------------------------------------

  x(sec) {
    const [a, b] = this.view;
    return ((sec - a) / (b - a)) * 100;
  },

  secAt(clientX) {
    const r = $("#pb-timeline").getBoundingClientRect();
    const [a, b] = this.view;
    return a + ((clientX - r.left) / r.width) * (b - a);
  },

  render() {
    const [a, b] = this.view;
    const span = b - a;
    // Tick spacing: the smallest "nice" step giving at most ~12 labels.
    const steps = [60, 300, 600, 900, 1800, 3600, 7200, 10800, 21600];
    const step = steps.find((s) => span / s <= 12) ?? 21600;
    const ticks = [];
    for (let t = Math.ceil(a / step) * step; t <= b; t += step) {
      ticks.push(`<div class="pb-tick${t % 3600 === 0 ? " major" : ""}" style="left:${this.x(t)}%"><span>${hms(t, false)}</span></div>`);
    }
    $("#pb-ticks").innerHTML = ticks.join("");
    $("#pb-cont").innerHTML = this.ranges
      .filter(([s, e]) => e >= a && s <= b)
      .map(([s, e]) => `<div style="left:${this.x(s)}%;width:${Math.max(this.x(e) - this.x(s), 0.2)}%"></div>`)
      .join("");
    $("#pb-events").innerHTML = this.events
      .filter((e) => e.endSec >= a && e.startSec <= b)
      .map((e) => {
        const left = this.x(e.startSec);
        const width = Math.max(this.x(e.endSec) - left, 0);
        const cls = `pb-ev${e.cached ? " cached" : ""}${this.current?.id === e.id ? " current" : ""}`;
        return `<div class="${cls}" style="left:${left}%;width:${width}%"></div>`;
      })
      .join("");
    this.renderCursor();
  },

  renderCursor() {
    const c = $("#pb-cursor");
    const v = $("#pb-video");
    let s;
    if (this.cont) {
      if (!this.cont.pos) return (c.hidden = true);
      s = this.cont.pos / 1000 - this.dayStart();
      // Follow the playhead when it runs off the right edge.
      const [a, b] = this.view;
      if (s > b && s < DAY && !this.pan) {
        const span = b - a;
        const na = Math.min(Math.max(0, s - span * 0.25), DAY - span);
        this.view = [na, na + span];
        return this.render();
      }
    } else if (!this.current || !v.src) return (c.hidden = true);
    else s = this.current.startSec + (v.currentTime || 0);
    const [a, b] = this.view;
    c.hidden = s < a || s > b;
    c.style.left = `${this.x(s)}%`;
  },

  renderList() {
    const list = $("#pb-list");
    list.innerHTML = "";
    for (const e of [...this.events].reverse()) {
      const b = document.createElement("button");
      b.className = `pb-chip${this.current?.id === e.id ? " current" : ""}`;
      b.dataset.id = e.id;
      b.innerHTML = `${e.start.slice(11)}<span class="dur">${Math.max(1, e.endSec - e.startSec)}s</span>`;
      b.addEventListener("click", () => this.play(e));
      list.append(b);
    }
  },

  zoom(factor, centerSec) {
    const [a, b] = this.view;
    const c = centerSec ?? (a + b) / 2;
    let span = Math.min(DAY, Math.max(120, (b - a) * factor));
    let na = c - ((c - a) / (b - a)) * span;
    na = Math.min(Math.max(0, na), DAY - span);
    this.view = [na, na + span];
    this.render();
  },

  // The recording under the pointer, or the nearest one within a few pixels.
  eventAt(clientX) {
    const s = this.secAt(clientX);
    const r = $("#pb-timeline").getBoundingClientRect();
    const tol = (6 / r.width) * (this.view[1] - this.view[0]);
    let best = null;
    let bestD = Infinity;
    for (const e of this.events) {
      const d = s < e.startSec ? e.startSec - s : s > e.endSec ? s - e.endSec : 0;
      if (d < bestD) [best, bestD] = [e, d];
    }
    return bestD <= tol ? best : null;
  },

  // ---- playing --------------------------------------------------------------------------

  /** Play the 24/7 recording from `sec` (seconds into this day). */
  playAt(sec) {
    if (!frames) return this.msg("24/7 playback needs a browser with WebCodecs (Chrome or Edge).");
    const t = Math.floor(this.dayStart() + Math.max(0, sec));
    if (t > Date.now() / 1000 - 5) return this.msg("That moment hasn't been recorded yet.");
    this.stopClip();
    this.current = null;
    $("#pb-video").hidden = true;
    $("#player-canvas").hidden = false;
    $("#pb-cc").hidden = false;
    $("#pb-cc-play").textContent = "Pause";
    $("#pb-cc-mute").textContent = "Unmute";
    $("#pb-cc-time").textContent = clock(t * 1000);
    this.cont = { t, pos: null };
    frames.onPosition = (ms) => {
      if (!this.cont) return;
      this.cont.pos = ms;
      const now = performance.now();
      if (now - (this.cont.drawnAt ?? 0) < 200) return;
      this.cont.drawnAt = now;
      $("#pb-cc-time").textContent = clock(ms);
      this.renderCursor();
    };
    frames.onEnded = () => this.msg("Reached the end of the 24/7 recording.");
    frames.start(this.sn, { playback: { t } });
    this.msg("");
    this.render();
    this.renderList();
  },

  /** Jump within the 24/7 recording by `delta` seconds from what's on screen. */
  jump(delta) {
    if (!this.cont) return;
    const at = (this.cont.pos ?? this.cont.t * 1000) / 1000 - this.dayStart();
    this.playAt(at + delta);
  },

  togglePause() {
    if (!this.cont) return;
    if (frames.paused) frames.resume();
    else frames.pause();
    $("#pb-cc-play").textContent = frames.paused ? "Play" : "Pause";
  },

  play(e) {
    this.stopCont();
    this.current = e;
    const v = $("#pb-video");
    const url = `/api/devices/${this.sn}/events/${e.id}/video`;
    this.msg(e.cached ? `Playing ${e.start.slice(11)}…` : `Fetching ${e.start.slice(11)} from the HomeBase…`);
    v.src = url;
    v.play().catch((err) => {
      // Chrome blocks autoplay with sound without a recent click; fall back to muted.
      if (err?.name === "NotAllowedError" && !v.muted) {
        v.muted = true;
        v.play().catch(() => {});
        this.msg("Playing muted (the browser blocked sound); use the speaker icon to unmute.");
      }
    });
    // Keep the clip in view and mark it.
    const [a, b] = this.view;
    if (e.startSec < a || e.endSec > b) {
      const span = b - a;
      const na = Math.min(Math.max(0, e.startSec - span / 2), DAY - span);
      this.view = [na, na + span];
    }
    this.render();
    this.renderList();
    $(`#pb-list [data-id="${e.id}"]`)?.scrollIntoView({ block: "nearest", inline: "center" });
    this.prefetchNext();
  },

  next() {
    if (!this.current) return null;
    const i = this.events.findIndex((e) => e.id === this.current.id);
    return i >= 0 ? this.events[i + 1] ?? null : null;
  },

  // Ask the server to fetch the next clip now so auto-play doesn't wait on the HomeBase.
  prefetchNext() {
    const n = this.next();
    if (!n || n.cached || !$("#pb-autonext").checked) return;
    const sn = this.sn;
    fetch(`/api/devices/${sn}/events/${n.id}/video`, { headers: { range: "bytes=0-0" } })
      .then((r) => {
        r.body?.cancel();
        if (r.ok) n.cached = true;
        if (this.sn === sn) this.render();
      })
      .catch(() => {});
  },
};

function setTab(tab) {
  playerTab = tab;
  for (const b of document.querySelectorAll("#player-tabs button")) b.classList.toggle("on", b.dataset.tab === tab);
  const live = tab === "live";
  $("#pb").hidden = live;
  $("#pb-video").hidden = live;
  $("#player-mode").hidden = !live;
  $("#player-unmute").hidden = !live;
  $("#ptz").hidden = !live || !ptz.has;
  if (live) {
    pb.stopVideo();
    if (currentSn && $("#player-video").hidden && $("#player-canvas").hidden) startCurrent();
  } else {
    // Stop the live stream while watching recordings (it competes for the camera's Wi-Fi).
    mse.stop();
    frames?.stop();
    $("#player-video").hidden = true;
    $("#player-canvas").hidden = true;
    $("#player-status").textContent = "";
    pb.show();
  }
  aim.update();
}

for (const b of document.querySelectorAll("#player-tabs button")) b.addEventListener("click", () => setTab(b.dataset.tab));

$("#pb-date").addEventListener("change", (e) => {
  if (!e.target.value) return;
  pb.day = e.target.value;
  pb.current = null;
  pb.stopVideo();
  pb.loadDay();
});
for (const [id, delta] of [["#pb-prev-day", -1], ["#pb-next-day", 1]]) {
  $(id).addEventListener("click", () => {
    const d = new Date(`${pb.day}T12:00:00`);
    d.setDate(d.getDate() + delta);
    if (isoDay(d) > isoDay(new Date())) return;
    pb.day = isoDay(d);
    $("#pb-date").value = pb.day;
    pb.current = null;
    pb.stopVideo();
    pb.loadDay();
  });
}
$("#pb-zoom-in").addEventListener("click", () => pb.zoom(0.5, pb.current ? (pb.current.startSec + pb.current.endSec) / 2 : undefined));
$("#pb-zoom-out").addEventListener("click", () => pb.zoom(2));

const tl = $("#pb-timeline");
tl.addEventListener("wheel", (e) => {
  e.preventDefault();
  pb.zoom(e.deltaY > 0 ? 1.25 : 0.8, pb.secAt(e.clientX));
}, { passive: false });
tl.addEventListener("pointerdown", (e) => {
  pb.pan = { x: e.clientX, view: [...pb.view], moved: false };
  tl.setPointerCapture(e.pointerId);
});
tl.addEventListener("pointermove", (e) => {
  const hover = $("#pb-hover");
  if (pb.pan) {
    const dx = e.clientX - pb.pan.x;
    if (Math.abs(dx) > 3) pb.pan.moved = true;
    if (pb.pan.moved) {
      tl.classList.add("panning");
      const [a, b] = pb.pan.view;
      const shift = (-dx / tl.getBoundingClientRect().width) * (b - a);
      const na = Math.min(Math.max(0, a + shift), DAY - (b - a));
      pb.view = [na, na + (b - a)];
      pb.render();
    }
  }
  const s = pb.secAt(e.clientX);
  const ev = pb.eventAt(e.clientX);
  hover.hidden = false;
  hover.style.left = `${e.clientX - tl.getBoundingClientRect().left}px`;
  const at = hms(Math.min(Math.max(s, 0), DAY - 1));
  hover.textContent = ev ? `${ev.start.slice(11)} · ${Math.max(1, ev.endSec - ev.startSec)}s` : pb.covered(s) ? `▶ ${at}` : at;
});
tl.addEventListener("pointerleave", () => ($("#pb-hover").hidden = true));
tl.addEventListener("pointerup", (e) => {
  const moved = pb.pan?.moved;
  pb.pan = null;
  tl.classList.remove("panning");
  if (moved) return;
  const ev = pb.eventAt(e.clientX);
  const s = pb.secAt(e.clientX);
  // With 24/7 footage the timeline is continuous: play from the click (an event from just before it starts).
  if (frames && pb.covered(ev ? ev.startSec : s)) pb.playAt(ev ? ev.startSec - 2 : s);
  else if (ev) pb.play(ev);
});

$("#pb-cc-play").addEventListener("click", () => pb.togglePause());
$("#pb-cc-back").addEventListener("click", () => pb.jump(-30));
$("#pb-cc-fwd").addEventListener("click", () => pb.jump(30));
$("#pb-cc-mute").addEventListener("click", () => {
  if (!pb.cont) return;
  const on = !frames.audioCtx;
  frames.setMuted(!on);
  $("#pb-cc-mute").textContent = on ? "Mute" : "Unmute";
});
document.addEventListener("keydown", (e) => {
  if ($("#player").hidden || playerTab !== "playback" || !pb.cont || e.repeat) return;
  if (e.target.closest?.("input, select, textarea, button")) return;
  if (e.key === " ") pb.togglePause();
  else if (e.key === "ArrowLeft") pb.jump(-30);
  else if (e.key === "ArrowRight") pb.jump(30);
  else return;
  e.preventDefault();
});

const pbVideo = $("#pb-video");
pbVideo.addEventListener("timeupdate", () => pb.renderCursor());
pbVideo.addEventListener("playing", () => {
  if (pb.current) {
    pb.msg(`${pb.current.start.slice(11)} – ${pb.current.end.slice(11)}`);
    if (!pb.current.cached) {
      pb.current.cached = true;
      pb.render();
    }
  }
});
pbVideo.addEventListener("ended", () => {
  const n = pb.next();
  if (n && $("#pb-autonext").checked) pb.play(n);
});
pbVideo.addEventListener("error", () => {
  if (pb.current && pbVideo.getAttribute("src")) pb.msg(`Couldn't play ${pb.current.start.slice(11)} (the HomeBase may have deleted it).`);
});

// ------------------------------------------------------------------------------------------

renderAuth(await api("/api/auth"));
connectEvents();
