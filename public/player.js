// eufyX web — the player: one view where the right edge of today's timeline is live and everything left of it is
// the recordings (a port of the Android app's PlayerController / PlayerScreen).
//
// Which stream runs (live, the 24/7 recording, or an event clip), the day being browsed, autoplay, seeking, and
// switching between them without the picture going blank: the outgoing picture stays on screen until the incoming
// stream has one. Plus the S4's pan/tilt pad, the aim crosshair on its wide lens, digital zoom, stats and the menu.

import {
  $, h, ic, icon, frag, api, enc, prefs, DAY, todayIso, dayStartOf, shiftDay, dayLabel, clock12, compactDay, EVENT_LABEL,
  typesOf, plural, duration, toast, spinner, reducedMotion,
} from "./util.js";
import { store, camState, hasPtz, recordsContinuously, learnContinuous, routeOf, stationOf } from "./state.js";
import { FramePlayer, LivePlayer, lowLatencySupported } from "./media.js";
import { Timeline, pendingMessage } from "./timeline.js";

/** A gap after the last saved 24/7 footage longer than this is a gap in the recording, not footage still being saved. */
const PENDING_MAX_S = 15 * 60;
const SPEEDS = [1, 2, 4, 8, 16];
/** The crop of a stacked dual-lens frame (wide on top, PTZ below) for each lens shown. */
const VIEW_BOX = { both: "none", wide: "inset(0 0 50% 0)", ptz: "inset(50% 0 0 0)" };
/**
 * The S4's lens choices. Live they're asked of the camera (one lens, picture-in-picture or both: see lib/lens.mjs);
 * a recording is always both lenses stacked, cropped here (picture-in-picture shows both).
 */
const LENSES = ["both", "wide", "ptz", "pip", "pipptz"];
/** Picture-in-picture with the wide lens main: the PTZ inset's box, fractions of the frame (the start's pip_cord). */
const PIP_INSET = { x0: 0.65, y0: 0.65 };
/** Ranges are polled this often near the live edge (the HomeBase pushes no updates; a query costs it ~300 ms). */
const RANGE_POLL_MS = 30_000;
/** "Near the live edge": the playhead within this of the last saved footage or of now. */
const NEAR_EDGE_S = 600;
const NV_OPTIONS = [[1, "Infrared"], [2, "Spotlight"], [0, "Off"]]; // the eufy app's names and order
const NV_LABELS = { 0: "Off", 1: "Infrared", 2: "Spotlight", 3: "Infrared (always on)" };
/** Where the events list can't sit beside or below the picture and is a drawer over it (style.css has the same). */
const NARROW_SCREEN = matchMedia("(max-width: 1199px)");
const SHORT_SCREEN = matchMedia("(max-height: 640px)");

/** Day data across player openings: "sn|day" → {events, ranges, at}. */
const dayCache = new Map();

/**
 * Whether a cached day can be used as is: read after the day was over (plus 10 minutes for the HomeBase to close
 * its last 24/7 file), it's final; read while it was still going on (the player opened yesterday, or just after
 * midnight), only for a minute.
 */
const dayFresh = (hit, iso) => !!hit && (hit.at >= (dayStartOf(iso) + DAY + 600) * 1000 || Date.now() - hit.at < 60_000);

// ---- crosshair ----------------------------------------------------------------------------------------

export const CROSSHAIRS = [["RING", "Ring"], ["BRACKETS", "Brackets"], ["CROSS", "Cross"], ["RETICLE", "Scope"], ["OFF", "Off"]];
export const crosshairStyle = () => {
  const s = prefs.get("crosshair", "BRACKETS");
  return CROSSHAIRS.some(([k]) => k === s) ? s : "BRACKETS";
};

/** One style, drawn twice in a 64-unit box: a soft dark copy under it so it reads on bright and dark scenes alike. */
export function crosshairSvg(style, cls = "") {
  const c = 32;
  const marks = (dot) => {
    switch (style) {
      case "RING":
        return `<circle cx="${c}" cy="${c}" r="13" fill="none"/><circle cx="${c}" cy="${c}" r="${dot ? 2 : 3}" stroke="none" fill="currentColor"/>`;
      case "BRACKETS": {
        const hh = 15;
        const l = 6;
        let p = "";
        for (const [sx, sy] of [[-1, -1], [1, -1], [-1, 1], [1, 1]]) {
          const x = c + sx * hh;
          const y = c + sy * hh;
          p += `M${x - sx * l} ${y}L${x} ${y}L${x} ${y - sy * l}`;
        }
        return `<path d="${p}" fill="none"/><circle cx="${c}" cy="${c}" r="${dot ? 1.8 : 2.8}" stroke="none" fill="currentColor"/>`;
      }
      case "CROSS": {
        const g = 5;
        const n = 11;
        return `<path d="M${c - g - n} ${c}H${c - g}M${c + g} ${c}H${c + g + n}M${c} ${c - g - n}V${c - g}M${c} ${c + g}V${c + g + n}" fill="none"/>`;
      }
      case "RETICLE": {
        const r = 15;
        const t = 6;
        return `<circle cx="${c}" cy="${c}" r="${r}" fill="none"/><path d="M${c - r} ${c}h${t}M${c + r - t} ${c}h${t}M${c} ${c - r}v${t}M${c} ${c + r - t}v${t}" fill="none"/><circle cx="${c}" cy="${c}" r="${dot ? 1.5 : 2.5}" stroke="none" fill="currentColor"/>`;
      }
      default:
        return `<path d="M${c - 9} ${c + 9}L${c + 9} ${c - 9}" fill="none"/>`;
    }
  };
  return `<svg class="xh ${cls}" viewBox="0 0 64 64" stroke-linecap="round" aria-hidden="true"><g stroke="rgba(0,0,0,.55)" color="rgba(0,0,0,.55)" stroke-width="3.6">${marks(false)}</g><g stroke="currentColor" stroke-width="1.6">${marks(true)}</g></svg>`;
}

// ---- helpers ------------------------------------------------------------------------------------------

const setText = (el, t) => {
  if (el._t !== t) {
    el._t = t;
    el.textContent = t;
  }
};
const setHidden = (el, v) => {
  if (el.hidden !== !!v) el.hidden = !!v;
};
const behindLabel = (s) => {
  if (s < 60) return `${s} s behind`;
  if (s < 3600) return `${Math.floor(s / 60)} min behind`;
  const hh = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return m ? `${hh} h ${m} min behind` : `${hh} h behind`;
};
const mod = (a, n) => ((a % n) + n) % n;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// =========================================================================================================

export class Player {
  /**
   * opts: {tab: "live" | "playback", event: {id, day}, at: unix s, record: id}
   * hooks: {onClose(), onEvents(sn, day)}
   */
  constructor(root, sn, opts = {}, hooks = {}) {
    this.root = root;
    this.sn = sn;
    this.hooks = hooks;
    this.disposers = [];

    // what the view is showing
    this.tab = "live"; // "live" | "playback"
    this.mode = null; // null | "cont" | "clip"
    this.clip = null;
    this.paused = false;
    this.pending = null; // a switch under way: "live" | "cont" | "clip", until its first picture
    this.onScreen = null; // the kind of stream whose picture is on screen
    this.target = null; // {ms, at}: a 24/7 seek on its way
    this.seekLost = null; // ms of a seek the stream closed under (offered again)
    this.awaitFlush = false;
    this.message = null;
    this.hint = null;
    this.disabled = false; // live refused: the camera is switched off

    // the day being browsed
    this.day = todayIso();
    this.loadedDay = null;
    this.ranges = [];
    this.events = [];
    this.prevDay = null;
    this.nextDay = null;
    this.loading = false;
    this.loadSeq = 0;
    this.autoplay = null;

    // settings
    this.speed = SPEEDS.includes(Number(prefs.get("pb-speed", 1))) ? Number(prefs.get("pb-speed", 1)) : 1;
    this.muted = !!prefs.get("muted", false);
    this.lens = prefs.get(`view.${sn}`, "both");
    if (!LENSES.includes(this.lens)) this.lens = "both";
    // ("liveMode", not the old "mode" key: a value left over from the old page kept everyone in the soundless mode.)
    this.liveMode = lowLatencySupported && prefs.get("liveMode", "low-latency") !== "compatible" ? "low-latency" : "compatible";
    this.clipEnd = ["next", "loop", "stop"].includes(prefs.get("clip-end", "next")) ? prefs.get("clip-end", "next") : "next";
    this.crosshair = crosshairStyle();
    this.sideOpen = prefs.get("side-open", true) !== false;

    this.build();
    this.frames = lowLatencySupported ? new FramePlayer(this.el.canvas) : null;
    this.mse = new LivePlayer(this.el.liveVideo);
    this.applyLens();
    this.bindMedia();

    this.tl = new Timeline(this.el.tl, {
      span: opts.event || opts.at ? 1800 : prefs.get("tl-span", 3 * 3600),
      onSeek: (s) => this.seekNear(s),
      onLive: (band) => this.goLive(band),
      onSpan: (s) => prefs.set("tl-span", Math.round(s)),
    });

    this.zoom = new Zoom(this);
    this.ptz = new PtzPanel(this);
    this.aim = new Aim(this);
    this.skipper = new TapSkip((s) => this.skip(s), this.el);

    this.bindStage();
    this.bindKeys();
    this.watch();
    this.loop();

    this.wantRecord = opts.record ?? null;
    this.wantPath = opts.path ?? null;
    if (opts.at) this.showPlaybackAt(Number(opts.at));
    else if (opts.event) this.showPlayback(opts.event);
    else if (opts.tab === "playback" || !this.canLive) this.showPlayback();
    else this.showLive();
    this.el.root.focus({ preventScroll: true });
  }

  get device() {
    return store.bySn.get(this.sn);
  }
  get canLive() {
    const d = this.device;
    return !this.disabled && (!d || camState(d) === "on");
  }
  get continuous() {
    return !!this.frames && recordsContinuously(this.sn);
  }
  /** Playback as a day timeline (24/7 footage to scrub through), else the day's events as clips. */
  get timelineView() {
    return this.continuous || this.ranges.length > 0;
  }
  dayStart(d = this.day) {
    return dayStartOf(d);
  }
  isToday() {
    return this.day === todayIso();
  }
  covered(sec) {
    return !!this.frames && this.ranges.some(([a, b]) => sec >= a && sec < b);
  }
  nowSec(nowMs = Date.now()) {
    return nowMs / 1000 - this.dayStart();
  }

  /** Today, a camera recording 24/7: where the stretch the HomeBase hasn't saved yet starts (it runs to now). */
  pendingFrom(now = this.nowSec()) {
    if (!this.isToday()) return null;
    const end = this.ranges.at(-1)?.[1];
    if (end == null) return null;
    return now - end >= 0 && now - end <= PENDING_MAX_S ? end : null;
  }

  /** Seconds of the day of the picture on screen (or where a seek is headed). */
  headSec() {
    if (this.target) return this.target.ms / 1000 - this.dayStart();
    if (this.pending === "clip" && this.clip) return this.clip.startSec;
    return this.playheadSec();
  }
  playheadSec() {
    if (this.mode === "cont") return this.frames?.position ? this.frames.position / 1000 - this.dayStart() : null;
    if (this.mode === "clip" && this.clip) {
      const v = this.el.clipVideo;
      return this.clip.startSec + (this.onScreen === "clip" ? v.currentTime || 0 : 0);
    }
    return null;
  }
  /** How far behind live the picture is (seconds), today; null when live or on another day. */
  behindSec() {
    if (this.tab === "live" || !this.isToday()) return null;
    const at = this.headSec();
    if (at == null) return null;
    return Math.max(0, Math.round(this.nowSec() - at));
  }

  showHint(text) {
    this.hint = text;
    clearTimeout(this.hintTimer);
    this.hintTimer = setTimeout(() => (this.hint = null), 3500);
  }

  // =====================================================================================================
  // Live
  // =====================================================================================================

  /** Live from scratch (opening the player, trying again after it failed). */
  showLive() {
    this.stopPlayback();
    this.tab = "live";
    this.message = null;
    this.startLive();
    this.showToday(true);
  }

  /** To the live edge from wherever the view is: the picture on screen stays until live has one. */
  goLive(band = false) {
    if (!this.canLive) {
      this.message = camState(this.device) === "offline" ? "Live isn't available: the camera is offline." : "Live isn't available: the camera is off.";
      return;
    }
    if (band) {
      const pf = this.pendingFrom();
      if (pf != null) this.showHint(pendingMessage(this.nowSec() - pf));
    }
    if (this.tab === "live") {
      // Already live: LIVE after the stream failed tries again.
      if (!this.pending && ["error", "ended", "idle"].includes(this.livePhase())) this.showLive();
      return;
    }
    this.message = null;
    this.tab = "live";
    this.mode = null;
    this.paused = false;
    this.target = null;
    this.resumeAt = null;
    this.autoplay = null;
    this.waitingForEvent = false;
    if (this.onScreen !== "clip") this.stopClipVideo();
    this.clip = null;
    this.showToday();
    this.startLive();
  }

  livePhase() {
    return this.liveMode === "low-latency" ? this.frames.phase : this.mse.phase;
  }

  startLive() {
    this.pending = this.onScreen ? "live" : null;
    this.target = null;
    if (this.liveMode === "low-latency") {
      const f = this.frames;
      f.onPosition = f.onFlush = f.onEnded = null;
      f.onFirstFrame = () => this.picture("live");
      f.onError = (msg) => this.liveRefused(msg);
      f.liveLens = this.lens;
      f.start(this.sn);
      if (!this.muted) f.setMuted(false);
    } else {
      this.frames?.stop();
      this.mse.onFirstFrame = () => this.picture("live");
      this.mse.onError = (msg) => this.liveRefused(msg);
      this.el.liveVideo.muted = this.muted;
      this.mse.start(this.sn, this.lens);
    }
  }

  /** A dual-lens camera (the S4): its lens can be chosen. */
  get dualCam() {
    return /^T8172/i.test(String(this.device?.model ?? "")) || this.isDual();
  }

  /** Live failed because the camera is switched off: show its recordings instead. */
  liveRefused(msg) {
    if (msg?.name !== "CameraDisabledError" || this.tab !== "live") return false;
    this.disabled = true;
    queueMicrotask(() => {
      this.showPlayback();
      this.message = "This camera is switched off, so there's no live view. Showing its recordings.";
    });
    return true;
  }

  /** A stream's first picture: it takes over the screen (and the one it replaces stops). */
  picture(kind) {
    if (kind === "live" && this.tab !== "live") return;
    if (kind === "clip" && this.mode !== "clip") return;
    if (kind === "cont" && this.mode !== "cont") return;
    this.pending = null;
    this.onScreen = kind;
    if (kind === "clip") {
      this.frames?.stop();
      this.mse.stop();
      this.show("clip");
    } else {
      this.stopClipVideo();
      if (kind === "live" && this.liveMode === "compatible") this.show("mse");
      else {
        this.mse.stop();
        this.show("canvas");
      }
    }
  }

  show(surface) {
    this.surface = surface;
    this.el.stage.dataset.surface = surface;
    this.zoom.apply();
  }

  /** The view is on today (the live edge is there): load it if another day is shown. `afterPicture`: live is starting; let it have the link first. */
  showToday(afterPicture = false) {
    const today = todayIso();
    if (this.day === today && this.loadedDay === today) return;
    clearTimeout(this.todayTimer);
    this.day = today;
    this.autoplay = null;
    this.loadedDay = today;
    if (!afterPicture) return this.loadDay();
    this.ranges = [];
    this.events = [];
    this.prevDay = this.nextDay = null;
    const started = performance.now();
    const wait = () => {
      if (this.closed || this.day !== today) return;
      if (this.livePhase?.() === "playing" || performance.now() - started > 4000) {
        if (!this.loading) this.loadDay();
      } else this.todayTimer = setTimeout(wait, 200);
    };
    this.todayTimer = setTimeout(wait, 200);
  }

  // =====================================================================================================
  // Playback
  // =====================================================================================================

  showPlayback(event = null) {
    this.stopPlayback();
    this.resumeAt = null;
    this.tab = "playback";
    this.message = null;
    this.day = event?.day ?? todayIso();
    this.autoplay = event?.id ?? true;
    if (event) this.tl.setSpan(1800);
    this.loadDay();
  }

  /** From a notification: the recording it's about (by the station's id, else the time). */
  showPlaybackAt(atSec) {
    this.stopPlayback();
    this.resumeAt = null;
    this.tab = "playback";
    this.message = null;
    const d = new Date(atSec * 1000);
    this.day = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
    this.autoplay = { at: atSec };
    this.tl.setSpan(1800);
    this.loadDay();
  }

  setDay(iso, auto = null) {
    if (iso > todayIso()) return;
    this.stopPlayback();
    this.resumeAt = null;
    this.tab = "playback";
    this.message = null;
    this.day = iso;
    this.autoplay = auto;
    this.loadDay();
  }

  /** A day's 24/7 footage (seconds of that day). */
  async rangesOf(day) {
    if (!this.frames) return [];
    const from = this.dayStart(day);
    const to = Math.min(from + DAY, Math.floor(Date.now() / 1000));
    if (to <= from) return [];
    const r = await api(`/api/devices/${enc(this.sn)}/continuous?from=${from}&to=${to}`);
    return r.ranges.map((x) => [Math.max(0, x.start - from), Math.min(DAY, x.end - from)]).filter(([a, b]) => b > a);
  }
  async eventsOf(day) {
    return (await api(`/api/devices/${enc(this.sn)}/events?date=${compactDay(day)}`)).events;
  }

  /** A day's events and 24/7 ranges: at once from what's known, then fresh from the HomeBase. */
  loadDay({ prefill = null, keepAdjacent = false } = {}) {
    const seq = ++this.loadSeq;
    clearTimeout(this.todayTimer);
    this.waitingForEvent = false;
    const d = this.day;
    this.loadedDay = d;
    const key = `${this.sn}|${d}`;
    const hit = dayCache.get(key);
    const src = hit ?? prefill;
    this.ranges = src?.ranges ?? [];
    this.rangesAt = hit?.at ?? 0; // how old they are (the live-edge poll reads them again when they're old)
    this.events = src?.events ?? [];
    if (!keepAdjacent) this.prevDay = this.nextDay = null;
    const done = () => {
      this.loading = false;
      if (!this.events.length && !this.ranges.length && this.autoplay == null && this.tab === "playback") this.message = "Nothing recorded on this day.";
      this.maybeAutoplay();
      this.loadAdjacent();
    };
    if (dayFresh(hit, d)) return done();
    this.loading = true;
    const stale = () => seq !== this.loadSeq || this.closed;
    Promise.allSettled([this.eventsOf(d), this.rangesOf(d)]).then(([ev, rg]) => {
      if (stale()) return;
      if (rg.status === "fulfilled") {
        this.ranges = rg.value;
        this.rangesAt = Date.now();
        if (rg.value.length) learnContinuous(this.sn, true);
      }
      if (ev.status === "fulfilled") this.events = ev.value;
      if (ev.status === "fulfilled" || rg.status === "fulfilled") dayCache.set(key, { events: this.events, ranges: this.ranges, at: Date.now() });
      if (ev.status === "rejected" && rg.status === "rejected" && this.tab === "playback") {
        this.loading = false;
        this.message = `Couldn't load this day: ${ev.reason?.message ?? ev.reason}`;
        this.maybeAutoplay();
        return;
      }
      done();
    });
  }

  /** The days either side, for the timeline (after the day itself: the HomeBase answers one thing at a time). */
  async loadAdjacent() {
    const d = this.day;
    const fetchDay = async (iso) => {
      const hit = dayCache.get(`${this.sn}|${iso}`);
      if (dayFresh(hit, iso)) return { ranges: hit.ranges, events: hit.events };
      let ok = 0;
      const ranges = await this.rangesOf(iso).then((v) => (ok++, v), () => []);
      const events = await this.eventsOf(iso).then((v) => (ok++, v), () => []);
      if (ok) dayCache.set(`${this.sn}|${iso}`, { ranges, events, at: Date.now() });
      return { ranges, events };
    };
    if (!this.prevDay) {
      const span = await fetchDay(shiftDay(d, -1));
      if (this.day === d && !this.closed) this.prevDay = span;
    }
    if (this.day !== d || this.closed) return; // another day meanwhile: its own load reads its neighbours
    if (!this.nextDay && d < todayIso()) {
      const span = await fetchDay(shiftDay(d, 1));
      if (this.day === d && !this.closed) this.nextDay = span;
    }
  }

  /** The timeline came to rest in the day before or after: that day becomes the one shown, playing from there. */
  /** `follow`: 24/7 playback simply played past midnight: the day under it changes, the stream carries on. */
  crossDay(sec, { follow = false } = {}) {
    const forward = sec >= DAY;
    const d = shiftDay(this.day, forward ? 1 : -1);
    if (d > todayIso()) return;
    const at = forward ? sec - DAY : sec + DAY;
    const cur = { ranges: this.ranges, events: this.events };
    const adj = forward ? this.nextDay : this.prevDay;
    this.resumeAt = null;
    this.message = null;
    this.day = d;
    if (forward) {
      this.nextDay = null;
      this.prevDay = cur;
    } else {
      this.prevDay = null;
      this.nextDay = cur;
    }
    this.autoplay = follow ? null : { seekAt: at };
    this.loadDay({ prefill: adj, keepAdjacent: true });
  }

  maybeAutoplay() {
    if (this.backgrounded || this.closed) return;
    const a = this.autoplay;
    if (a == null) return;
    this.autoplay = null;
    // Went live meanwhile: only a day scrolled into (which can start from live) still plays.
    if (this.tab !== "playback" && !(a && a.seekAt != null)) return;
    if (a && a.seekAt != null) return this.seekNear(a.seekAt);
    if (typeof a === "string" && a !== "latest") {
      const e = this.events.find((x) => x.id === a);
      if (e) this.playEvent(e);
      else this.message = "That event isn't on the HomeBase any more.";
      return;
    }
    if (a === "latest") {
      const e = this.events.at(-1);
      if (e) this.playEvent(e);
      else if (this.ranges.length) this.seekTo(this.ranges.at(-1)[1] - 60);
      return;
    }
    if (a && a.at != null) {
      // From a notification: the event that started around then (eufy's push comes a few seconds in).
      const rel = a.at - this.dayStart();
      const e = (this.wantRecord && this.events.find((x) => x.id === String(this.wantRecord))) ??
        this.events.filter((x) => Math.abs(x.startSec - rel) <= 90).sort((x, y) => Math.abs(x.startSec - rel) - Math.abs(y.startSec - rel))[0];
      const sec = Math.max(0, rel - 10);
      if (e) this.playEvent(e);
      else if (this.timelineView && this.covered(sec)) this.seekTo(sec);
      else this.playUnderWay(a.at);
      return;
    }
    if (this.ranges.length && this.isToday()) {
      // Today: start ~10 minutes ago (or 10 minutes before the end of the footage before then, if there's a gap).
      const t = this.nowSec() - 600;
      const r = [...this.ranges].reverse().find(([s0]) => s0 <= t);
      this.seekTo(!r ? this.ranges[0][0] : t < r[1] ? t : Math.max(r[0], r[1] - 600));
    } else if (this.ranges.length) this.seekTo(this.ranges[0][0]);
    // Clips start from the newest (what just happened), a 24/7 camera's day from its first event.
    else if (this.events.length) this.playClip(this.timelineView ? this.events[0] : this.events.at(-1));
    else if (this.isToday()) this.findLatestDay();
    else this.message = "Nothing recorded on this day.";
  }

  /**
   * A notification's recording isn't listed yet: the camera is still recording it (the HomeBase lists an event only
   * once it ends). Play its file as it is written, from its start, following it to the end (lib/underway.mjs); none
   * found there: wait for the listing as before. Once it ends, the finished event is read in so Play replays it.
   */
  playUnderWay(atSec) {
    const f = this.frames;
    if (!f) return this.waitForEventAt(atSec);
    this.autoplay = null;
    this.tab = "playback";
    this.mode = "cont";
    this.clip = null;
    this.paused = false;
    this.message = null;
    this.target = null;
    this.seekLost = null;
    this.underwayEvent = null;
    this.mse.stop();
    this.pending = this.onScreen === "clip" ? "cont" : null;
    if (this.onScreen === "live") this.onScreen = "cont";
    this.awaitFlush = false;
    f.onFlush = null;
    f.onPosition = null;
    f.onFirstFrame = () => this.picture("cont");
    f.onError = (msg) => {
      if (msg.code !== "none" || this.frames !== f || this.mode !== "cont") return false;
      f.stop();
      this.mode = null;
      this.waitForEventAt(atSec);
      return true;
    };
    f.onEnded = async () => {
      // The finished recording is listed a few seconds after it ends: read the day again, so Play replays it.
      const seq = this.loadSeq;
      for (let i = 0; i < 4 && !this.underwayEvent; i++) {
        await sleep(i ? 3000 : 1500);
        if (seq !== this.loadSeq || this.closed) return;
        let fresh;
        try {
          fresh = await this.eventsOf(this.day);
        } catch {
          continue;
        }
        if (seq !== this.loadSeq) return;
        this.events = fresh;
        const rel = atSec - this.dayStart();
        this.underwayEvent = (this.wantRecord && fresh.find((x) => x.id === String(this.wantRecord))) ??
          fresh.filter((x) => Math.abs(x.startSec - rel) <= 90).sort((x, y) => Math.abs(x.startSec - rel) - Math.abs(y.startSec - rel))[0] ?? null;
      }
    };
    f.start(this.sn, { playback: { underway: { at: atSec, path: this.wantPath }, speed: 1, audio: !this.muted } });
    if (!this.muted) f.setMuted(false);
  }

  /** A notification's recording isn't listed yet (the camera is still recording): look again a few times. */
  async waitForEventAt(atSec) {
    this.message = "Finding the recording…";
    this.waitingForEvent = true;
    const seq = ++this.loadSeq;
    for (let i = 0; i < 6; i++) {
      if (i > 0) await sleep(3000);
      if (seq !== this.loadSeq || this.tab !== "playback" || this.closed || !this.waitingForEvent) return;
      let fresh;
      try {
        fresh = await this.eventsOf(this.day);
      } catch {
        continue;
      }
      if (seq !== this.loadSeq) return;
      this.events = fresh;
      const rel = atSec - this.dayStart();
      const e = (this.wantRecord && fresh.find((x) => x.id === String(this.wantRecord))) ??
        fresh.filter((x) => Math.abs(x.startSec - rel) <= 90).sort((x, y) => Math.abs(x.startSec - rel) - Math.abs(y.startSec - rel))[0];
      if (e) {
        this.waitingForEvent = false;
        this.message = null;
        return this.playEvent(e);
      }
    }
    this.waitingForEvent = false;
    this.message = "That recording isn't on the HomeBase (yet).";
  }

  /** Look back up to two weeks for the newest day with recordings and open it. */
  async findLatestDay() {
    const seq = this.loadSeq;
    for (let i = 1; i <= 14; i++) {
      const iso = shiftDay(todayIso(), -i);
      let ev;
      try {
        ev = await this.eventsOf(iso);
      } catch {
        continue;
      }
      if (this.tab !== "playback" || seq !== this.loadSeq || this.mode || this.closed) return;
      if (ev.length) {
        this.setDay(iso, "latest");
        this.message = `Nothing recorded today. Showing ${dayLabel(iso)}, the most recent day with recordings.`;
        return;
      }
    }
    if (seq === this.loadSeq) this.message = "Nothing recorded in the last two weeks.";
  }

  playEvent(e) {
    if (this.covered(e.startSec)) this.seekTo(e.startSec - 2);
    else this.playClip(e);
  }

  /**
   * 24/7 from `sec` of the day: in the running stream if there is one, else a new one (the picture on screen stays
   * until the recording has one). Today, in the stretch not saved yet: live.
   */
  seekTo(sec, hold = false) {
    this.autoplay = null;
    if (this.canLive) {
      const pf = this.pendingFrom();
      if (pf != null && sec >= pf) return this.goLive(true);
    }
    let ms = (this.dayStart() + Math.max(0, sec)) * 1000;
    ms = Math.min(ms, Date.now() - 4000);
    this.message = null;
    this.paused = hold;
    this.tab = "playback";
    this.mode = "cont";
    this.target = { ms, at: performance.now() };
    this.seekLost = null;
    const f = this.frames;
    if (!f) return;
    if (this.onScreen !== "clip") this.stopClipVideo();
    this.clip = null;
    if (f.playback && !f.playback.underway && f.open && !f.failed && this.onScreen !== "clip") {
      this.pending = null;
      this.awaitFlush = true;
      if (f.paused && !hold) f.resume();
      f.seek(ms, hold);
      return;
    }
    this.startCont(ms, hold);
  }

  startCont(ms, hold) {
    const f = this.frames;
    this.mse.stop();
    this.pending = this.onScreen === "clip" ? "cont" : null;
    if (this.onScreen === "live") this.onScreen = "cont"; // the frozen live picture stays, dimmed, under "Seeking to…"
    this.awaitFlush = false;
    f.onFlush = () => (this.awaitFlush = false);
    f.onPosition = () => {
      if (this.awaitFlush || !this.target) return;
      this.target = null;
    };
    f.onFirstFrame = () => this.picture("cont");
    f.onEnded = () => {
      if (!this.isToday()) this.message = "Reached the end of the recording.";
    };
    f.onError = null;
    f.start(this.sn, { playback: { t: ms / 1000, speed: this.speed, audio: !this.muted } });
    if (!this.muted) f.setMuted(false);
    if (hold) f.seek(ms, true);
  }

  playClip(e) {
    this.autoplay = null;
    this.tab = "playback";
    this.mode = "clip";
    this.clip = e;
    this.paused = false;
    this.message = null;
    this.target = null;
    this.pending = this.onScreen ? "clip" : null;
    this.clipError = false;
    const v = this.el.clipVideo;
    v.src = `/api/devices/${enc(this.sn)}/events/${enc(e.id)}/video`;
    v.muted = this.muted;
    v.playbackRate = 1;
    this.clipLoading = true;
    v.play().catch((err) => {
      if (err?.name === "NotAllowedError" && !v.muted) {
        v.muted = true;
        v.play().catch(() => {});
      }
    });
    this.prefetchNext();
  }

  /** Fetch the next clip now so "Next" doesn't wait on the HomeBase. */
  prefetchNext() {
    if (this.timelineView || this.clipEnd !== "next" || !this.clip) return;
    const i = this.events.findIndex((x) => x.id === this.clip.id);
    const n = i >= 0 ? this.events[i + 1] : null;
    if (!n || n.cached) return;
    fetch(`/api/devices/${enc(this.sn)}/events/${enc(n.id)}/video`, { headers: { range: "bytes=0-0" } })
      .then((r) => {
        r.body?.cancel();
        if (r.ok) n.cached = true;
      })
      .catch(() => {});
  }

  /** The timeline came to rest at `sec`: play from there (in a gap: the event there, else the next recording). */
  seekNear(sec) {
    if (sec < 0 || sec >= DAY) return this.crossDay(sec);
    if (this.isToday()) {
      // The live edge, or the stretch just before it that isn't saved yet: live (or, with the camera off, the newest footage).
      const now = this.nowSec();
      const pf = this.pendingFrom(now);
      const inBand = pf != null && sec >= pf;
      if (inBand || sec >= now) {
        // An event there has its own file, saved and listed seconds after it ends: play it.
        const there = sec < now - 5 && this.events.find((e) => sec >= e.startSec - 2 && sec <= e.endSec);
        if (there) return this.playClip(there);
        if (this.canLive) return this.goLive(inBand && sec < now - 5);
        if (pf != null) {
          this.showHint(pendingMessage(now - pf));
          return this.seekTo(Math.max(this.ranges.at(-1)[0], pf - 10));
        }
        this.message = "That hasn't happened yet.";
        return;
      }
    }
    if (this.covered(sec)) return this.seekTo(sec);
    const there = this.events.find((e) => sec >= e.startSec - 2 && sec <= e.endSec);
    if (there) return this.playClip(there);
    const nextRange = this.frames ? this.ranges.find(([a]) => a > sec)?.[0] : undefined;
    const nextEvent = this.events.find((e) => e.startSec > sec);
    if (nextRange != null && (!nextEvent || nextRange <= nextEvent.startSec)) return this.seekTo(nextRange);
    if (nextEvent) return this.playEvent(nextEvent);
    // Nothing recorded after it today: what comes next is live.
    if (this.isToday() && this.canLive) return this.goLive();
    // Nothing more this day (the camera was off until after midnight): on to the next recording, on a later day
    // (its own seekNear from midnight carries on forward, to live at the latest), never back to before the gap.
    if (!this.isToday()) return this.crossDay(DAY);
    if (this.ranges.length) return this.seekTo(Math.max(this.ranges.at(-1)[0], this.ranges.at(-1)[1] - 10));
    if (this.events.length) return this.playEvent(this.events.at(-1));
    this.message = `Nothing recorded at ${clock12(sec)}.`;
  }

  togglePlay() {
    if (this.tab === "live") return;
    if (this.mode == null) {
      if (this.loading) {
        this.autoplay ??= true; // plays once the day is in (a day's own autoplay wins)
        return;
      }
      if (this.resumeAt != null && this.covered(this.resumeAt)) return this.seekTo(this.resumeAt);
      this.autoplay = true;
      return this.maybeAutoplay();
    }
    if (this.mode === "cont") {
      const f = this.frames;
      if (f.failed || !f.open || f.phase === "ended") {
        // A recording played while it was written, now listed: play it again from its start.
        if (f.playback?.underway && this.underwayEvent) return this.playEvent(this.underwayEvent);
        const s = this.headSec();
        if (s != null) this.seekTo(s);
        return;
      }
      this.paused = !this.paused;
      if (this.paused) f.pause();
      else f.resume();
    } else if (this.mode === "clip") {
      const v = this.el.clipVideo;
      if (v.paused) {
        this.paused = false;
        v.play().catch(() => {});
      } else {
        this.paused = true;
        v.pause();
      }
    }
  }

  /** Clips: play / pause; once it has ended (or failed), play it again. */
  clipPlayPause() {
    const v = this.el.clipVideo;
    if (this.clip && this.mode === "clip" && (v.ended || this.clipError)) return this.playClip(this.clip);
    this.togglePlay();
  }

  skip(seconds) {
    const pos = this.headSec();
    if (pos == null || this.tab !== "playback") return;
    const t = Math.min(Math.max(pos + seconds, 0), DAY - 1);
    // (Into a hole in the footage: the next recording, as when the timeline is let go there.)
    if (this.mode === "cont") return this.covered(t) ? this.seekTo(t) : this.seekNear(t);
    const c = this.clip;
    if (!c) return;
    const v = this.el.clipVideo;
    const into = t - c.startSec;
    if (into >= 0 && into <= (v.duration || c.endSec - c.startSec)) {
      v.currentTime = into;
      this.skipFlash = performance.now();
    } else if (this.covered(t)) this.seekTo(t);
    else {
      const e = this.events.find((x) => t >= x.startSec - 2 && t <= x.endSec);
      if (e && e.id !== c.id) this.playClip(e);
    }
  }

  changeSpeed(v) {
    if (!SPEEDS.includes(v)) return;
    this.speed = v;
    prefs.set("pb-speed", v);
    if (this.mode === "cont") this.frames.setSpeed(v);
    if (!this.muted && v !== 1 && this.mode === "cont") this.showHint("Sound plays at 1× only");
  }

  /** Previous / next event from the picture on screen; past the day's last one, today, comes live. */
  nextEvent(forward) {
    const pos = this.tab === "live" ? this.nowSec() : (this.headSec() ?? 0);
    const e = forward ? this.events.find((x) => x.startSec > pos + 3) : [...this.events].reverse().find((x) => x.startSec < pos - 3);
    if (e) this.playEvent(e);
    else if (forward && this.isToday() && this.canLive) this.goLive();
  }
  hasEvent(forward) {
    const pos = this.tab === "live" ? this.nowSec() : (this.headSec() ?? 0);
    if (forward) return this.events.some((x) => x.startSec > pos + 3) || (this.isToday() && this.canLive);
    return this.events.some((x) => x.startSec < pos - 3);
  }

  /** Resume the sound the browser held back until a click (called from a user gesture). */
  unlockAudio() {
    const ctx = this.frames?.audioCtx;
    if (ctx && ctx.state === "suspended") ctx.resume().catch(() => {});
  }

  /** True while the stream has sound the browser won't play until the page is clicked. */
  soundBlocked() {
    return !this.muted && this.frames?.audioCtx?.state === "suspended" && !this.frames?.paused;
  }

  toggleMute() {
    // Compatible mode's stream is video only (the browser's player can't take the cameras' audio as sent).
    if (this.tab === "live" && this.liveMode === "compatible" && this.muted) {
      this.showHint("No sound in Compatible mode: switch to Low latency (⋮ → Live mode)");
      return;
    }
    this.muted = !this.muted;
    prefs.set("muted", this.muted);
    this.unlockAudio();
    if (this.tab === "live") {
      if (this.liveMode === "low-latency") this.frames.setMuted(this.muted);
      else this.el.liveVideo.muted = this.muted;
    }
    if (this.mode === "cont") {
      this.frames.setAudio(!this.muted);
      if (!this.muted && this.speed !== 1) this.showHint("Sound plays at 1× only");
    }
    this.el.clipVideo.muted = this.muted;
  }

  chooseLens(v) {
    const prev = this.lens;
    this.lens = LENSES.includes(v) ? v : "both";
    prefs.set(`view.${this.sn}`, this.lens);
    this.zoom.reset();
    this.applyLens();
    if (this.lens === prev || this.tab !== "live" || !/^T8172/i.test(String(this.device?.model ?? ""))) return;
    // Live on the S4: the camera is asked for the new lens on the running stream (switched in place: the picture
    // on screen stays until the new one's first keyframe).
    if (this.liveMode === "low-latency") this.frames.setLens(this.lens);
    else if (this.onScreen === "live" || this.pending === "live") this.mse.start(this.sn, this.lens);
  }

  /**
   * The crop for a stacked frame (both lenses, one above the other): the lens chosen, or both for picture-in-picture
   * (a recording, or a live start that still sends the stacked picture). A single-lens frame is shown whole.
   */
  cropView() {
    return this.lens === "wide" || this.lens === "ptz" ? this.lens : "both";
  }

  applyLens() {
    if (this.frames) this.frames.view = this.cropView();
    this.syncVideoCrop();
  }

  /** The video elements crop only a stacked frame (geometry decides, not the lens asked for). */
  syncVideoCrop() {
    for (const v of [this.el.liveVideo, this.el.clipVideo]) {
      const box = v.videoWidth > 0 && v.videoHeight > v.videoWidth * 0.9 ? VIEW_BOX[this.cropView()] : "none";
      if (v._box !== box) {
        v._box = box;
        v.style.objectViewBox = box;
      }
    }
  }

  chooseLiveMode(m) {
    this.liveMode = m === "compatible" || !lowLatencySupported ? "compatible" : "low-latency";
    prefs.set("liveMode", this.liveMode);
    if (this.tab === "live") this.showLive();
  }

  chooseClipEnd(v) {
    this.clipEnd = v;
    prefs.set("clip-end", v);
  }

  chooseCrosshair(s) {
    this.crosshair = s;
    prefs.set("crosshair", s);
    this.aim.restyle();
  }

  /** A clip played to its end: the next one (later in the day), again, or stay on its last frame. Never live by itself. */
  clipEnded() {
    const c = this.clip;
    if (!c || this.mode !== "clip" || this.tab !== "playback" || this.clipEnd === "stop") return;
    setTimeout(() => {
      if (this.clip?.id !== c.id || this.mode !== "clip" || !this.el.clipVideo.ended || this.closed) return;
      if (this.clipEnd === "loop") return this.playClip(c);
      const i = this.events.findIndex((x) => x.id === c.id);
      const n = i >= 0 ? this.events[i + 1] : null;
      if (n) this.playEvent(n);
    }, 700);
  }

  // =====================================================================================================
  // Keeping up with now
  // =====================================================================================================

  watch() {
    // 24/7 playback that caught up with the end of what's saved: carry on into a newly saved file, or go live.
    this.catchTimer = setInterval(() => this.catchUp(), 500);
    // Today: the saved ranges every 30 s while the view is near the live edge (none further back: the HomeBase pushes
    // no updates and each query costs it ~300 ms; coming back near the edge with older ranges reads them at once),
    // the events every minute; past midnight, live moves on to the new day.
    let tick = 0;
    this.todayInterval = setInterval(async () => {
      tick++;
      if (this.backgrounded || this.loading || this.closed) return;
      if (this.tab === "live" && this.day !== todayIso()) return this.showToday();
      if (!this.isToday()) return;
      const d = this.day;
      if ((this.continuous || this.ranges.length) && this.nearLiveEdge() && Date.now() - (this.rangesAt ?? 0) >= RANGE_POLL_MS) await this.refreshRanges();
      if (tick % 12 === 0) {
        const ev = await this.eventsOf(d).catch(() => null);
        if (ev && this.day === d && !this.loading && JSON.stringify(ev.map((e) => e.id)) !== JSON.stringify(this.events.map((e) => e.id))) {
          this.events = ev;
          dayCache.set(`${this.sn}|${d}`, { events: ev, ranges: this.ranges, at: Date.now() });
        }
      }
    }, 5_000);
    // The tab in the background: stop streaming (battery, camera wake-ups, Wi-Fi) after a grace period.
    const vis = () => {
      clearTimeout(this.bgTimer);
      if (document.hidden) this.bgTimer = setTimeout(() => this.onBackground(), 20_000);
      else this.onForeground();
    };
    document.addEventListener("visibilitychange", vis);
    this.disposers.push(() => document.removeEventListener("visibilitychange", vis));
    // Opened in a tab that's already hidden (restored in the background): no event will come to say so.
    if (document.hidden) this.bgTimer = setTimeout(() => this.onBackground(), 20_000);
  }

  async catchUp() {
    if (this.tab !== "playback" || this.mode !== "cont" || this.pending || this.catchingUp) return;
    if (this.paused || this.backgrounded || !this.canLive || !this.isToday() || this.target) return;
    // A recording followed while it's written comes in bursts a few seconds apart, past the saved 24/7: not caught up.
    if (this.frames?.playback?.underway) return;
    const pos = this.playheadSec();
    const end = this.ranges.at(-1)?.[1];
    if (pos == null || end == null) return;
    const now = this.nowSec();
    if (now - end > PENDING_MAX_S || pos < end - 30) return;
    const f = this.frames;
    const quiet = f.lastVideoAt ? performance.now() - f.lastVideoAt : 0;
    const starved = f.phase === "ended" || (f.phase === "playing" && quiet > 2500);
    if (!starved) return;
    this.catchingUp = true;
    try {
      // The HomeBase saves 24/7 in ~5-minute files and a playback only reaches the files saved when it was
      // opened: if another one has landed since, carry on into it rather than jumping to live.
      await this.refreshRanges();
      if (this.tab !== "playback" || this.mode !== "cont" || this.pending || this.paused) return;
      const newEnd = this.ranges.at(-1)?.[1];
      if (newEnd != null && newEnd > pos + 5 && this.covered(pos + 1)) {
        this.seekTo(pos + 1);
        await sleep(3000);
        return;
      }
      this.showHint("Caught up · now live");
      this.goLive();
    } finally {
      this.catchingUp = false;
    }
  }

  /** Today, live or with the playhead within NEAR_EDGE_S of the last saved footage or of now. */
  nearLiveEdge() {
    if (!this.isToday()) return false;
    if (this.tab === "live") return true;
    const head = this.headSec();
    if (head == null) return false;
    const end = this.ranges.at(-1)?.[1];
    return head >= this.nowSec() - NEAR_EDGE_S || (end != null && head >= end - NEAR_EDGE_S);
  }

  async refreshRanges() {
    if (!this.isToday() || this.loading || !this.frames) return;
    this.rangesAt = Date.now();
    const d = this.day;
    const from = this.dayStart(d);
    let r;
    try {
      r = await api(`/api/devices/${enc(this.sn)}/continuous?from=${from}&to=${Math.floor(Date.now() / 1000)}`);
    } catch {
      return;
    }
    if (this.day !== d || this.loading) return;
    const fresh = r.ranges.map((x) => [Math.max(0, x.start - from), Math.min(DAY, x.end - from)]).filter(([a, b]) => b > a);
    if (fresh.length && JSON.stringify(fresh) !== JSON.stringify(this.ranges)) {
      this.ranges = fresh;
      const hit = dayCache.get(`${this.sn}|${d}`);
      if (hit) hit.ranges = fresh;
    }
  }

  onBackground() {
    if (this.backgrounded || this.closed) return;
    this.backgrounded = true;
    this.resumeAt = this.tab === "playback" ? (this.headSec() ?? this.resumeAt) : null;
    this.resumePaused = this.tab === "playback" && this.paused;
    this.stopPlayback();
    if (this.tab === "live") {
      this.frames?.stop();
      this.mse.stop();
    }
  }

  onForeground() {
    if (!this.backgrounded || this.closed) return;
    this.backgrounded = false;
    if (this.tab === "live") return this.showLive();
    if (this.autoplay != null) {
      if (!this.loading) this.maybeAutoplay();
      return;
    }
    const sec = this.resumeAt;
    if (sec == null) return;
    const clipThere = this.events.find((e) => sec >= e.startSec && sec <= e.endSec);
    if (this.covered(sec)) this.seekTo(sec, this.resumePaused);
    else if (clipThere) this.playClip(clipThere);
    else if (this.canLive && this.pendingFrom() != null && sec >= this.pendingFrom()) this.showLive();
  }

  stopPlayback() {
    this.frames?.stop();
    this.mse.stop();
    this.stopClipVideo();
    this.pending = null;
    this.onScreen = null;
    this.mode = null;
    this.clip = null;
    this.paused = false;
    this.target = null;
  }

  stopClipVideo() {
    const v = this.el.clipVideo;
    if (v.getAttribute("src")) {
      v.pause();
      v.removeAttribute("src");
      v.load();
    }
    this.clipLoading = false;
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    clearInterval(this.catchTimer);
    clearInterval(this.todayInterval);
    clearTimeout(this.todayTimer);
    clearTimeout(this.bgTimer);
    clearTimeout(this.hintTimer);
    cancelAnimationFrame(this.raf);
    this.stopPlayback();
    this.frames?.stop();
    this.mse.stop();
    this.tl.destroy();
    this.ptz.close();
    this.statsPanel?.close();
    this.closeMenu();
    for (const d of this.disposers) d();
    this.el.root.remove();
  }

  // =====================================================================================================
  // DOM
  // =====================================================================================================

  build() {
    const el = (this.el = {});
    const btn = (cls, iconName, label, onclick, text) =>
      h(`button.${cls}`, { type: "button", "aria-label": label, title: label, onclick, html: icon(iconName) + (text ? `<span>${text}</span>` : "") });

    el.canvas = h("canvas.pl-media.pl-canvas");
    el.liveVideo = h("video.pl-media.pl-live", { muted: true, playsInline: true, disablePictureInPicture: true });
    el.clipVideo = h("video.pl-media.pl-clip", { playsInline: true, preload: "auto" });
    el.dim = h("div.pl-dim");
    el.status = h("div.pl-status", { role: "status", "aria-live": "polite" });
    el.msg = h("div.pl-msg.fadeable", { role: "status" });
    el.hint = h("div.pl-hint");
    el.skipL = h("div.skip.skip-l", h("div.skip-arc"), h("div.skip-in", h("div.skip-chev", ic("left"), ic("left"), ic("left")), h("span.skip-n")));
    el.skipR = h("div.skip.skip-r", h("div.skip-arc"), h("div.skip-in", h("div.skip-chev", ic("right"), ic("right"), ic("right")), h("span.skip-n")));
    el.aim = h("div.aim.fade-target", { hidden: true, title: "Drag onto something in the wide view and let go: the PTZ lens turns to it" });
    el.zoomBadge = h("div.zoom-badge.fadeable", { hidden: true }, h("span.zoom-level", "1.0×"), btn("zoom-reset", "close", "Reset zoom (0)", (e) => {
      e.stopPropagation();
      this.zoom.reset(true);
    }));
    el.ptzBox = h("div.pl-ptz");
    // The PTZ lens's zoom, always in view on the S4 (like a map's): + / the level (click: back to 1x) / -, just above
    // the joystick (or the pad when it's open).
    el.pzIn = h("button.pz-btn", { type: "button", title: "Zoom in (+)", "aria-label": "Zoom the PTZ lens in", html: icon("plus") });
    el.pzLevel = h("button.pz-level", { type: "button", title: "Back to 1x", "aria-label": "PTZ zoom level" }, "1×");
    el.pzOut = h("button.pz-btn", { type: "button", title: "Zoom out (−)", "aria-label": "Zoom the PTZ lens out", html: icon("minus") });
    el.pzRail = h("div.pz-rail", { hidden: true }, el.pzIn, el.pzLevel, el.pzOut);
    el.ptzWrap = h("div.pl-ptzwrap.fadeable", { hidden: true }, el.pzRail, el.ptzBox);
    el.statsBox = h("div.pl-stats.fadeable", { hidden: true });
    el.stage = h("div.stage", { dataset: { surface: "canvas" } }, el.canvas, el.liveVideo, el.clipVideo, el.dim, el.skipL, el.skipR, el.status, el.aim, el.zoomBadge, el.msg, el.hint, el.ptzWrap, el.statsBox);

    // header: one pill split in two (back + name | route), then Events, sound, fullscreen, menu.
    // The route half is filled with its colour; the pill's rounded corners clip it, so it has no border of its own.
    el.name = h("span.pl-name");
    el.route = h("button.pl-route", { type: "button", hidden: true, onclick: () => this.toggleStats() });
    el.back = h("button.pl-title-main", { type: "button", title: "Back (Esc)", "aria-label": "Back", onclick: () => this.hooks.onClose?.() }, h("span.pl-back", { html: icon("back") }), el.name);
    el.title = h("div.glass.pl-title.fadeable", el.back, el.route);
    // Events opens and closes the list beside (or, on a small screen, over) the picture; the Events page itself is
    // one click further, from the list's header.
    el.eventsBtn = h("button.glass.pl-events.fadeable", { type: "button", title: "This camera's events (E)", "aria-pressed": "false", onclick: () => this.toggleSide(), html: `${icon("bell")}<span>Events</span>` });
    el.sound = btn("glass.round.fadeable", "sound", "Sound (M)", () => this.toggleMute());
    el.full = btn("glass.round.fadeable.pl-full", "expand", "Full screen, just the picture (F)", () => this.toggleFullscreen());
    el.more = btn("glass.round.fadeable", "more", "More", (e) => {
      e.stopPropagation();
      this.menuOpen ? this.closeMenu() : this.openMenu();
    });
    el.head = h("header.pl-head", el.title, h("span.grow"), el.eventsBtn, el.sound, el.full, el.more);

    // the strip: clock and day · transport · speed and LIVE, then the timeline
    el.clock = h("span.pl-clock");
    el.prevDay = btn("icon-btn.sm", "left", "Previous day", () => this.setDay(shiftDay(this.day, -1), "latest"));
    el.dayBtn = h("button.pl-day", { type: "button", title: "Pick a day", onclick: () => this.pickDay() });
    el.dateInput = h("input.pl-date", { type: "date", tabindex: "-1", "aria-hidden": "true" });
    el.dateInput.addEventListener("change", () => {
      const v = el.dateInput.value;
      if (!v) return;
      if (v === todayIso() && this.canLive) this.goLive();
      else this.setDay(v, true);
    });
    el.nextDay = btn("icon-btn.sm", "right", "Next day", () => {
      const next = shiftDay(this.day, 1);
      if (next === todayIso() && this.canLive) this.goLive();
      else this.setDay(next, "latest");
    });
    el.loading = spinner("sm");
    el.prev = btn("icon-btn", "prevClip", "Previous event", () => this.nextEvent(false));
    el.play = btn("play-btn", "play", "Play or pause (Space)", () => (this.clipStyle() ? this.clipPlayPause() : this.togglePlay()));
    el.next = btn("icon-btn", "nextClip", "Next event", () => this.nextEvent(true));
    el.transport = h("div.transport", el.prev, el.play, el.next);
    el.speed = h("button.speed-chip", { type: "button", title: "Playback speed ([ and ])", onclick: () => this.changeSpeed(SPEEDS[(SPEEDS.indexOf(this.speed) + 1) % SPEEDS.length]) });
    el.livePill = h("button.live-pill", { type: "button", onclick: () => this.goLive() });
    el.tl = h("canvas.tl", { "aria-label": "Timeline: drag to move through time, click to jump, ctrl + wheel to zoom" });
    el.strip = h(
      "div.strip",
      h("div.strip-row",
        h("div.strip-left", el.clock, h("div.daynav", el.prevDay, h("span.daywrap", el.dayBtn, el.dateInput), el.nextDay), el.loading),
        el.transport,
        h("div.strip-right", el.speed, el.livePill),
      ),
      el.tl,
    );

    // the clip list / the day's events
    el.listTitle = h("span.pl-list-title");
    el.allEvents = h("button.link-btn.pl-all-events", { type: "button", title: "Open the Events page for this camera", onclick: () => this.hooks.onEvents?.(this.sn, this.day) }, "See all events");
    el.listHead = h("div.pl-list-head", el.listTitle, el.allEvents, btn("icon-btn.sm.pl-side-close", "close", "Hide the list (E)", () => this.toggleSide(false)));
    el.list = h("div.pl-list", { role: "list" });
    el.side = h("aside.pl-side", el.listHead, el.list);

    el.left = h("div.pl-left", el.stage, el.head, el.strip);
    el.root = h("div.pl", { tabindex: "-1", role: "dialog", "aria-label": "Camera player" }, h("div.pl-main", el.left, el.side));
    el.root.classList.toggle("side-closed", !this.sideOpen);
    this.root.append(el.root);
  }

  bindMedia() {
    const v = this.el.clipVideo;
    v.addEventListener("playing", () => {
      this.clipLoading = false;
      this.picture("clip");
      if (this.clip && !this.clip.cached) {
        this.clip.cached = true;
        const e = this.events.find((x) => x.id === this.clip.id);
        if (e) e.cached = true;
      }
    });
    v.addEventListener("waiting", () => {
      if (this.mode === "clip") this.clipLoading = true;
    });
    v.addEventListener("seeked", () => (this.clipLoading = false));
    v.addEventListener("canplay", () => (this.clipLoading = false));
    v.addEventListener("ended", () => this.clipEnded());
    v.addEventListener("error", () => {
      if (this.clip && v.getAttribute("src")) {
        this.clipLoading = false;
        this.clipError = true;
        this.pending = null;
        // The live or 24/7 stream it was replacing kept going under the message: stop it, as the clip's first
        // picture would have (picture("clip")).
        if (this.mode === "clip" && this.onScreen !== "clip") {
          this.frames?.stop();
          this.mse.stop();
          this.onScreen = null;
          this.show("clip");
        }
        this.message = `Couldn't play the ${clock12(this.clip.startSec)} recording (the HomeBase may have deleted it).`;
      }
    });
  }

  pickDay() {
    const i = this.el.dateInput;
    i.max = todayIso();
    i.value = this.day;
    try {
      i.showPicker();
    } catch {
      i.focus();
    }
  }

  /**
   * Show or hide the clip / events list (the Events button, E). Beside or below the picture it's remembered; where
   * there's no room for it there (a 24/7 camera's timeline, or a short window, on a narrow screen) it's a drawer
   * over the picture instead, opened only when asked (never by itself when the player opens).
   */
  toggleSide(open) {
    if (this.sideIsDrawer()) {
      this.drawerOpen = open ?? !this.drawerOpen;
      this.el.root.classList.toggle("drawer-open", this.drawerOpen);
      return;
    }
    this.sideOpen = open ?? !this.sideOpen;
    prefs.set("side-open", this.sideOpen);
    this.el.root.classList.toggle("side-closed", !this.sideOpen);
  }

  /** The list is a drawer over the picture right now (the same conditions as style.css's media queries). */
  sideIsDrawer() {
    return NARROW_SCREEN.matches && (this.timelineView || SHORT_SCREEN.matches);
  }

  sideShown() {
    return this.sideIsDrawer() ? !!this.drawerOpen : this.sideOpen;
  }

  toggleFullscreen() {
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    else this.el.root.requestFullscreen?.().catch(() => {});
  }

  clipStyle() {
    return this.mode === "clip" || (this.mode == null && !this.timelineView);
  }

  // ---- stage input: double-click / double-tap to skip, click (or long-press) to aim, zoom and pan --------

  bindStage() {
    const stage = this.el.stage;
    let down = null;
    stage.addEventListener("pointerdown", (e) => {
      if (e.button > 0 || e.target.closest(".pl-ptzwrap, .pl-stats, .zoom-badge, .aim, .pl-msg, button")) return;
      down = { x: e.clientX, y: e.clientY, t: performance.now(), id: e.pointerId, moved: false };
      // Long press on the wide lens: put the crosshair there and aim.
      clearTimeout(this.pressTimer);
      if (this.aim.enabled()) {
        this.pressTimer = setTimeout(() => {
          if (!down || down.moved) return;
          const p = this.aim.toWide(down.x, down.y, false);
          if (!p) return;
          down.aimed = true;
          this.aim.pos = p;
          this.aim.update();
          this.aim.go();
        }, 550);
      }
    });
    stage.addEventListener("pointermove", (e) => {
      if (down && e.pointerId === down.id && Math.hypot(e.clientX - down.x, e.clientY - down.y) > 6) down.moved = true;
    });
    stage.addEventListener("pointerup", (e) => {
      clearTimeout(this.pressTimer);
      const d = down;
      down = null;
      if (!d || d.moved || d.aimed || e.pointerId !== d.id || this.zoom.suppressClick) return;
      if (performance.now() - d.t > 500) return;
      // Live on a PTZ camera: a click (or tap) on the wide lens puts the crosshair there and turns the PTZ lens to it.
      if (this.tab === "live" && this.aim.enabled()) {
        const p = this.aim.toWide(e.clientX, e.clientY, false);
        if (p) {
          this.aim.pos = p;
          this.aim.update(true);
          this.aim.go();
          return;
        }
      }
      // Double-click / double-tap either side to skip 10 s (playback); more clicks on that side add 10 s each.
      if (!(this.tab === "playback" && (this.mode === "cont" || this.mode === "clip"))) return;
      const r = stage.getBoundingClientRect();
      const side = e.clientX - r.left < r.width / 2 ? -1 : 1;
      this.skipper.click(side);
    });
    stage.addEventListener("pointercancel", () => {
      clearTimeout(this.pressTimer);
      down = null;
    });
    stage.addEventListener("dblclick", (e) => e.preventDefault());
  }

  bindKeys() {
    const onKey = (e) => {
      if (this.closed || e.ctrlKey || e.metaKey || e.altKey) return;
      if (e.target.closest?.("input, select, textarea, dialog")) return;
      const k = e.key;
      if (k === "Escape") {
        if (this.menuOpen) return this.closeMenu();
        if (this.sideIsDrawer() && this.drawerOpen) return this.toggleSide(false);
        if (document.fullscreenElement) return;
        this.hooks.onClose?.();
      } else if (k === " ") {
        if (this.tab === "playback") this.clipStyle() ? this.clipPlayPause() : this.togglePlay();
      } else if (k === "ArrowLeft" || k === "ArrowRight") {
        const dir = k === "ArrowLeft" ? -1 : 1;
        if (this.tab === "live" && this.ptz.isOpen) {
          if (!e.repeat) this.ptz.move(k === "ArrowLeft" ? "left" : "right", e.shiftKey);
        } else if (this.tab === "playback") this.skipper.key(dir * (e.shiftKey ? 60 : 10));
      } else if ((k === "ArrowUp" || k === "ArrowDown") && this.tab === "live" && this.ptz.isOpen) {
        if (!e.repeat) this.ptz.move(k === "ArrowUp" ? "up" : "down", e.shiftKey);
      } else if (k.toLowerCase() === "l") this.goLive();
      else if (k.toLowerCase() === "m") this.toggleMute();
      else if (k.toLowerCase() === "f") this.toggleFullscreen();
      else if (k.toLowerCase() === "e") this.toggleSide();
      else if (k === "[" || k === "]") {
        if (this.mode !== "cont") return;
        const i = SPEEDS.indexOf(this.speed);
        this.changeSpeed(SPEEDS[Math.min(SPEEDS.length - 1, Math.max(0, i + (k === "]" ? 1 : -1)))]);
      } else if (k === "0") this.zoom.reset(true);
      else if ((k === "+" || k === "=") && this.ptz.zoomShown()) this.ptz.setZoom(this.ptz.zoomValue + 1);
      else if (k === "-" && this.ptz.zoomShown()) this.ptz.setZoom(this.ptz.zoomValue - 1);
      else if (k.toLowerCase() === "h" && this.ptz.isOpen) this.ptz.home();
      else return;
      e.preventDefault();
    };
    document.addEventListener("keydown", onKey);
    this.disposers.push(() => document.removeEventListener("keydown", onKey));
    // Browsers keep sound off until the page is clicked or a key pressed: turn it on at the first one (and say so
    // while it's being held back).
    const unlock = () => this.unlockAudio();
    document.addEventListener("pointerdown", unlock, true);
    document.addEventListener("keydown", unlock, true);
    this.disposers.push(() => {
      document.removeEventListener("pointerdown", unlock, true);
      document.removeEventListener("keydown", unlock, true);
    });
    // Full screen is just the picture: everything else is hidden, and moving the pointer (or a tap) shows the way
    // out for a moment.
    let pokeTimer = 0;
    const poke = () => {
      if (!this.el.root.classList.contains("video-only")) return;
      this.el.root.classList.add("poke");
      clearTimeout(pokeTimer);
      pokeTimer = setTimeout(() => this.el.root.classList.remove("poke"), 2500);
    };
    this.el.root.addEventListener("pointermove", poke);
    this.el.root.addEventListener("pointerdown", poke);
    const fs = () => {
      const on = document.fullscreenElement === this.el.root;
      this.el.full.innerHTML = icon(on ? "collapse" : "expand");
      this.el.full.title = on ? "Leave full screen (F or Esc)" : "Full screen, just the picture (F)";
      this.el.root.classList.toggle("video-only", on);
      this.el.root.classList.remove("poke");
      if (on) this.closeMenu();
      setTimeout(() => this.aim.update(), 60);
    };
    document.addEventListener("fullscreenchange", fs);
    this.disposers.push(() => {
      document.removeEventListener("fullscreenchange", fs);
      clearTimeout(pokeTimer);
    });
  }

  // ---- per frame: everything on screen follows the state ---------------------------------------------

  loop() {
    this.raf = requestAnimationFrame(() => this.loop());
    this.sync();
  }

  sync() {
    const el = this.el;
    const d = this.device;
    // Played on past midnight: the next day is the one on screen now (its events, ranges and skips).
    if (this.mode === "cont" && !this.target && !this.loading && this.playheadSec() >= DAY + 1) this.crossDay(this.playheadSec(), { follow: true });
    const live = this.tab === "live";
    const today = this.isToday();
    const nowMs = Date.now();
    const nowSec = today ? this.nowSec(nowMs) : null;
    const tlView = this.timelineView;

    el.root.classList.toggle("is-live", live);
    el.root.classList.toggle("timeline-view", tlView);
    el.root.classList.toggle("clip-view", !tlView);
    setText(el.name, d?.name ?? this.sn);
    const title = `${d?.name ?? "Camera"} · eufyX`;
    if (document.title !== title) document.title = title;
    const labels = this.labelsFor(this.day);

    // the title pill's route half (and the Events button's open state: the layout can change under it)
    const sideShown = this.sideShown();
    if (sideShown !== this.lastSideShown) {
      this.lastSideShown = sideShown;
      el.eventsBtn.classList.toggle("on", sideShown);
      el.eventsBtn.setAttribute("aria-pressed", String(sideShown));
    }
    const route = routeOf(d);
    if (route !== this.lastRoute) {
      this.lastRoute = route;
      setHidden(el.route, !route);
      if (route) {
        el.route.className = `pl-route ${route}`;
        el.route.innerHTML = `${icon(route === "local" ? "home" : "globe")}<span>${route === "local" ? "Local" : "Remote"}</span>`;
        const st = stationOf(d);
        el.route.title = `${route === "local" ? "The server reaches the HomeBase on your local network" : "The HomeBase is reached over the internet"}${st?.properties?.ipAddress ? ` (${st.properties.ipAddress})` : ""}. Click for the stream's numbers.`;
      }
    }
    // sound
    const silent = this.tab === "live" && this.liveMode === "compatible"; // that stream has no sound
    const soundKey = this.muted || silent ? "mute" : "sound";
    const soundTitle = silent ? "No sound in Compatible mode (⋮ → Live mode)" : this.muted ? "Unmute (M)" : "Mute (M)";
    if (el.sound._k !== soundKey + soundTitle) {
      el.sound._k = soundKey + soundTitle;
      el.sound.innerHTML = icon(soundKey);
      el.sound.title = soundTitle;
      el.sound.classList.toggle("off", this.muted || silent);
    }
    // Sound waiting on a click (the browser's rule): say so, once per stream.
    if (this.soundBlocked() && this.frames?.audioInfo && !this._soundHinted) {
      this._soundHinted = true;
      this.showHint("Click anywhere to turn on the sound");
    }

    // clock and day
    const head = live ? nowSec : this.headSec();
    setText(el.clock, live ? clock12(Math.min(Math.max(nowSec ?? 0, 0), DAY - 1), { seconds: true }) : head == null ? "–:––:––" : clock12(mod(Math.floor(head), DAY), { seconds: true }));
    setText(el.dayBtn, labels.day);
    setHidden(el.nextDay, today);
    setHidden(el.loading, !this.loading);

    // transport (hidden while live, its room kept so nothing shifts)
    el.transport.classList.toggle("away", live);
    const clipStyle = this.clipStyle();
    const ended = this.mode === "clip" && (el.clipVideo.ended || this.clipError);
    const playing = !(this.paused || this.mode == null || ended || (this.mode === "cont" && this.frames?.phase === "ended"));
    const pk = playing ? "pause" : "play";
    if (el.play._k !== pk) {
      el.play._k = pk;
      el.play.innerHTML = icon(pk);
    }
    if (el.prev._k !== clipStyle) {
      el.prev._k = clipStyle;
      el.prev.title = clipStyle ? "Previous clip" : "Previous event";
      el.next.title = clipStyle ? "Next clip" : "Next event";
    }
    el.prev.disabled = !this.hasEvent(false);
    el.next.disabled = !this.hasEvent(true);

    // speed (24/7 only) and LIVE / behind
    const showSpeed = !live && this.mode !== "clip" && tlView;
    setHidden(el.speed, !showSpeed);
    setText(el.speed, `${this.speed}×`);
    setHidden(el.livePill, !this.canLive);
    if (this.canLive) {
      const behind = this.behindSec();
      const lk = live ? `live|${this.pending === "live"}` : `b|${behind == null ? "" : behindLabel(behind)}`;
      if (el.livePill._k !== lk) {
        el.livePill._k = lk;
        el.livePill.classList.toggle("on", live);
        el.livePill.classList.toggle("pulsing", live && this.pending === "live");
        el.livePill.innerHTML = live
          ? '<i class="live-dot"></i><span>LIVE</span>'
          : `<span>${[behind == null ? null : behindLabel(behind), "Go live"].filter(Boolean).join(" · ")}</span>${icon("fastForward")}`;
        el.livePill.title = live ? "Live (L)" : "Go to live (L)";
      }
    }

    // timeline
    const pf = nowSec != null ? this.pendingFrom(nowSec) : null;
    const cur = this.currentEventId(head);
    this.tl.update({
      ranges: this.ranges,
      events: this.events,
      prev: this.prevDay,
      next: this.nextDay,
      nowSec,
      playhead: live ? nowSec : head,
      live,
      pendingFrom: pf,
      liveOffered: nowSec != null && this.canLive,
      hasNext: !today,
      dayKey: this.dayStart(),
      prevLabel: labels.prev,
      nextLabel: labels.next,
      // Only clips (no 24/7): while live there's nothing to scrub through (click an event to play it); while a clip
      // plays, scrubbing snaps to the clip it comes to rest on (or the next one).
      scrubbable: tlView || !live,
      snap: !tlView,
      highlight: cur,
    });

    // status over the picture
    this.syncStatus();
    setText(el.msg, this.message ?? "");
    setHidden(el.msg, !this.message);
    if (this.hint !== el.hint._h) {
      el.hint._h = this.hint;
      if (this.hint) {
        el.hint.innerHTML = "";
        el.hint.append(h(this.hint.startsWith("Still") ? "span.hint-stripes" : "i.live-dot"), h("span", this.hint));
      }
      el.hint.classList.toggle("on", !!this.hint);
    }

    // list
    this.syncList(cur);

    // PTZ: live on a pan/tilt camera
    // (Opened straight from a link, the device list may arrive after the player.)
    if (hasPtz(d) && !this.ptzLoading) {
      this.ptzLoading = true;
      this.ptz.load();
    }
    this.ptz.sync(live && hasPtz(d));
    this.syncPictureBox();
    if (this.menuOpen) {
      const mk = `${this.tab}|${this.isDual()}|${tlView}|${this.mode}|${!!this.nv}`;
      if (mk !== this.menuKey) {
        this.menuKey = mk;
        this.refreshMenu();
      }
    }
  }

  labelsFor(day) {
    const k = `${day}|${todayIso()}`;
    if (this._labels?.k !== k) this._labels = { k, day: dayLabel(day), prev: dayLabel(shiftDay(day, -1)), next: dayLabel(shiftDay(day, 1)) };
    return this._labels;
  }

  /** Where the picture sits in the stage (contain): the pad and the hint keep inside its corner. */
  syncPictureBox() {
    const el = this.el;
    this.syncVideoCrop();
    const m = this.zoom.visible();
    const iw = m.tagName === "CANVAS" ? m.width : m.videoWidth;
    const stacked = m.tagName !== "CANVAS" && m.videoHeight > m.videoWidth * 0.9;
    const ih = m.tagName === "CANVAS" ? m.height : m.videoHeight / (stacked && this.cropView() !== "both" ? 2 : 1);
    const w = el.stage.clientWidth;
    const hh = el.stage.clientHeight;
    let r = 0;
    let b = 0;
    if (iw > 2 && ih > 2 && w && hh) {
      const k = Math.min(w / iw, hh / ih);
      r = Math.max(0, Math.floor((w - iw * k) / 2));
      b = Math.max(0, Math.floor((hh - ih * k) / 2));
    }
    const key = `${r}|${b}`;
    if (el.stage._pb !== key) {
      el.stage._pb = key;
      el.stage.style.setProperty("--pic-r", `${r}px`);
      el.stage.style.setProperty("--pic-b", `${b}px`);
    }
  }

  currentEventId(head) {
    if (this.mode === "clip") return this.clip?.id ?? null;
    if (head == null || this.tab === "live") return null;
    return this.events.find((e) => head >= e.startSec - 2 && head <= e.endSec)?.id ?? null;
  }

  syncStatus() {
    const el = this.el;
    let key = "";
    let node = null;
    let dim = false;
    const hasPicture = !!this.onScreen;
    const phase = this.tab === "live" ? this.livePhase() : this.mode === "cont" ? this.frames?.phase : null;
    const err = this.tab === "live" ? (this.liveMode === "low-latency" ? this.frames.error : this.mse.error) : this.frames?.error;
    // Live failed while switching to it (from playback): the switch is over, or the "Going live" pill would stay
    // for good over the old picture, the error and its "Try again" never shown and LIVE doing nothing.
    if (this.pending === "live" && this.tab === "live" && (phase === "error" || phase === "ended")) this.pending = null;
    // The 24/7 stream ended or closed under a seek with no error message (so the phase is "ended", not "error"):
    // nothing will answer the seek, and "Seeking to…" would stay for good. Say so, with a retry.
    if (this.target && this.tab === "playback" && this.mode === "cont" && phase === "ended" && (!this.frames?.open || !this.awaitFlush)) {
      this.seekLost = this.target.ms;
      this.target = null;
    }
    if ((this.pending === "live" || this.pending === "clip") && hasPicture) {
      key = `pill|${this.pending}`;
      node = () => h("div.status-pill", spinner("sm"), h("span", this.pending === "live" ? "Going live" : "Opening the clip"));
    } else if (this.target && this.tab === "playback" && phase !== "error") {
      const sec = this.target.ms / 1000 - this.dayStart();
      dim = hasPicture;
      key = `seek|${Math.floor(sec)}`;
      node = () => h("div.status-col", spinner("lg"), sec >= 0 && sec < DAY ? h("span", `Seeking to ${clock12(sec, { seconds: true })}`) : null);
    } else if (phase === "connecting") {
      key = `conn|${err ?? ""}`;
      node = () => h("div.status-col", spinner("lg"), err ? h("span", err) : null);
    } else if (phase === "error") {
      key = `err|${err}`;
      node = () => h("div.status-box", err || "Stream error", this.tab === "live" ? h("button.link-btn", { type: "button", onclick: () => this.showLive() }, "Try again") : null);
    } else if (phase === "ended" && this.tab === "live") {
      key = `end|${err}`;
      node = () => h("div.status-box", err || "The stream ended.", h("button.link-btn", { type: "button", onclick: () => this.showLive() }, "Try again"));
    } else if (phase === "ended" && this.seekLost != null && this.tab === "playback" && this.mode === "cont") {
      const ms = this.seekLost;
      key = `seeklost|${ms}|${err}`;
      node = () => h("div.status-box", err || "Nothing played from there.", h("button.link-btn", { type: "button", onclick: () => this.seekTo(ms / 1000 - this.dayStart()) }, "Try again"));
    } else if (this.mode === "clip" && this.clipLoading && !this.clipError) {
      key = "clipwait";
      node = () => h("div.status-col", spinner("lg"), this.clip && !this.clip.cached ? h("span", "Fetching the recording from the HomeBase…") : null);
    } else if (!hasPicture && this.loading && this.tab === "playback") {
      key = "loading";
      node = () => spinner("lg");
    }
    el.dim.classList.toggle("on", dim);
    if (key !== el.status._k) {
      el.status._k = key;
      el.status.replaceChildren(...(node ? [node()] : []));
    }
  }

  syncList(cur) {
    const el = this.el;
    const tlView = this.timelineView;
    const key = `${tlView}|${this.day}|${this.loading}|${this.events.length}`;
    if (el.list._k !== key || el.list._ev !== this.events) {
      el.list._k = key;
      el.list._ev = this.events;
      el.list._cur = undefined;
      setText(el.listTitle, `${tlView ? "Events" : "Clips"} · ${dayLabel(this.day)}${this.events.length ? ` · ${this.events.length}` : ""}`);
      // Clips in time order (live comes after the last); a 24/7 camera's events newest first.
      const list = tlView ? [...this.events].reverse() : this.events;
      if (!list.length) {
        el.list.replaceChildren(h("div.pl-list-empty", this.loading ? spinner("sm") : `No events ${dayLabel(this.day) === "Today" || dayLabel(this.day) === "Yesterday" ? dayLabel(this.day).toLowerCase() : `on ${dayLabel(this.day)}`}.`));
      } else {
        // Picked from the drawer (over the picture): out of the way, so the clip can be seen.
        const pick = (e) => {
          if (this.sideIsDrawer()) this.toggleSide(false);
          this.playEvent(e);
        };
        el.list.replaceChildren(...list.map((e) => eventRow(e, null, () => pick(e), { sn: this.sn })));
      }
    }
    const curKey = cur ?? (this.tab === "live" && !tlView ? "__live" : null);
    if (el.list._cur !== curKey) {
      el.list._cur = curKey;
      for (const r of el.list.querySelectorAll(".ev-row.on")) r.classList.remove("on");
      const row = cur ? el.list.querySelector(`[data-id="${CSS.escape(cur)}"]`) : null;
      if (row) {
        row.classList.add("on");
        row.scrollIntoView({ block: "nearest", behavior: reducedMotion() ? "auto" : "smooth" });
      } else if (curKey === "__live") el.list.lastElementChild?.scrollIntoView({ block: "nearest" });
    }
  }

  // ---- menu ----------------------------------------------------------------------------------------------

  openMenu() {
    this.menuOpen = true;
    this.menu = h("div.pl-menu.fadeable", { role: "menu" });
    this.el.left.append(this.menu);
    this.refreshMenu();
    this.menuAway = (e) => {
      if (!this.menu?.contains(e.target) && !this.el.more.contains(e.target)) this.closeMenu();
    };
    setTimeout(() => document.addEventListener("pointerdown", this.menuAway), 0);
    if (this.tab === "live") {
      this.loadNightVision();
      this.loadResolution();
    }
  }

  closeMenu() {
    if (!this.menuOpen) return;
    this.menuOpen = false;
    document.removeEventListener("pointerdown", this.menuAway);
    this.menu?.remove();
    this.menu = null;
  }

  refreshMenu() {
    const m = this.menu;
    if (!m) return;
    this.menuAt = performance.now();
    const keepScroll = m.scrollTop;
    const d = this.device;
    const dual = this.dualCam;
    const seg = (opts, cur, onPick) =>
      h("div.seg", { role: "radiogroup" }, opts.map(([v, label]) => h("button", { type: "button", class: String(v) === String(cur) ? "on" : "", role: "radio", "aria-checked": String(String(v) === String(cur)), onclick: () => {
        onPick(v);
        this.refreshMenu();
      } }, label)));
    const row = (label, content, iconName) => h("div.menu-row", h("div.menu-label", iconName && ic(iconName), label), content);
    const kids = [];
    if (dual && this.tab === "live") {
      // Live: asked of the camera. Picture-in-picture: one lens full, the other in a corner (main lens below).
      const pip = this.lens === "pip" || this.lens === "pipptz";
      kids.push(row("Lens", seg([["both", "Both"], ["wide", "Wide"], ["ptz", "PTZ"], ["pip", "PiP"]], pip ? "pip" : this.lens, (v) => this.chooseLens(v === "pip" && pip ? this.lens : v)), "lens"));
      if (pip) kids.push(row("PiP main", seg([["pip", "Wide"], ["pipptz", "PTZ"]], this.lens, (v) => this.chooseLens(v)), "pip"));
    } else if (dual) kids.push(row("Lens", seg([["both", "Both"], ["wide", "Wide"], ["ptz", "PTZ"]], this.cropView(), (v) => this.chooseLens(v)), "lens"));
    if (this.tab === "playback" && this.timelineView && this.mode !== "clip") kids.push(row("Speed", seg(SPEEDS.map((s) => [s, `${s}×`]), this.speed, (v) => this.changeSpeed(Number(v))), "fastForward"));
    if (!this.timelineView) kids.push(row("When a clip ends", seg([["next", "Next"], ["loop", "Loop"], ["stop", "Stop"]], this.clipEnd, (v) => this.chooseClipEnd(v)), "repeat"));
    if (this.tab === "live" && dual && hasPtz(d)) {
      kids.push(row("Aim crosshair", h("div.swatches", CROSSHAIRS.map(([k, label]) => h("button.swatch", { type: "button", class: k === this.crosshair ? "on" : "", title: label, "aria-label": label, html: crosshairSvg(k), onclick: () => {
        this.chooseCrosshair(k);
        this.refreshMenu();
      } }))), "target"));
    }
    if (this.tab === "live" && this.nv && this.nv.values.length) {
      kids.push(row("Night vision", seg(this.nv.values.map((v) => [v, NV_LABELS[v] ?? `Mode ${v}`]), this.nv.current, (v) => this.setNightVision(Number(v))), "moon"));
    }
    if (this.tab === "live" && this.res) {
      kids.push(row("Resolution", seg(this.res.options.map((o) => [o.value, o.short]), this.res.current, (v) => this.setResolution(Number(v))), "resolution"));
    }
    if (lowLatencySupported && this.tab === "live") kids.push(row("Live mode", seg([["low-latency", "Low latency"], ["compatible", "Compatible"]], this.liveMode, (v) => this.chooseLiveMode(v)), "live"));
    kids.push(h("button.menu-item", { type: "button", onclick: () => {
      this.toggleMute();
      this.refreshMenu();
    }, html: `${icon(this.muted ? "mute" : "sound")}<span>${this.muted ? "Sound off" : "Sound on"}</span><kbd>M</kbd>` }));
    kids.push(h("button.menu-item", { type: "button", onclick: () => {
      this.toggleStats();
      this.closeMenu();
    }, html: `${icon("stats")}<span>Stream numbers</span>` }));
    // The event being watched (the clip, or the one under the playhead): download its clip.
    const curId = this.currentEventId(this.headSec());
    const curEv = curId == null ? null : (this.mode === "clip" && this.clip?.id === curId ? this.clip : this.events.find((e) => e.id === curId));
    if (curEv) {
      const busy = clipDownloading(this.sn, curEv.id);
      kids.push(h("button.menu-item", { type: "button", disabled: busy, onclick: () => {
        downloadClip(this.sn, curEv, d?.name, () => this.menu && this.refreshMenu());
        this.closeMenu();
      }, html: `${icon("download")}<span>${busy ? "Downloading the clip…" : "Download this event's clip"}</span>` }));
    }
    const cov = this.ranges.reduce((t, [a, b]) => t + b - a, 0);
    kids.push(h("div.menu-foot", `${plural(this.events.length, "event")} ${dayLabel(this.day).toLowerCase() === "today" ? "today" : `on ${dayLabel(this.day)}`}${cov ? ` · 24/7 ${(cov / 3600).toFixed(1)} h` : ""}`));
    m.replaceChildren(...kids);
    m.scrollTop = keepScroll;
  }

  /** The PTZ lens is in the picture: a stacked frame not cropped to the wide lens, or a live PTZ / PiP stream. */
  ptzOnScreen() {
    if (this.isDual()) return this.cropView() !== "wide";
    return this.tab === "live" && ["ptz", "pip", "pipptz"].includes(this.lens);
  }

  isDual() {
    const f = this.frames;
    if (this.surface === "canvas" && f?.frameW) return f.frameH > f.frameW * 0.9;
    const v = this.surface === "clip" ? this.el.clipVideo : this.el.liveVideo;
    return v.videoWidth > 0 && v.videoHeight > v.videoWidth * 0.9;
  }

  /** Night vision: the camera's own setting (written through the SDK's nightVision property). */
  async loadNightVision() {
    const d = this.device;
    const v = d?.properties?.nightVision;
    if (typeof v !== "number" || this.nv?.loaded) return;
    let values = [1, 2, 0];
    try {
      const spec = findSpec((await api(`/api/devices/${enc(this.sn)}/describe`)).describe);
      if (spec?.writable === false) return;
      if (Array.isArray(spec?.values) && spec.values.length) values = spec.values.map(Number);
    } catch {}
    if (!values.includes(v)) values.push(v);
    values.sort((a, b) => [1, 3, 2, 0].indexOf(a) - [1, 3, 2, 0].indexOf(b));
    this.nv = { values, current: v, loaded: true };
    if (this.menuOpen) this.refreshMenu();
  }

  async setNightVision(value) {
    const prev = this.nv.current;
    this.nv.current = value;
    try {
      await api(`/api/devices/${enc(this.sn)}/control`, { property: "nightVision", value });
      const d = this.device;
      if (d?.properties) d.properties.nightVision = value;
      this.showHint(`Night vision: ${NV_LABELS[value] ?? value}`);
    } catch (e) {
      this.nv.current = prev;
      this.message = `Couldn't change night vision: ${e.message}`;
    }
    if (this.menuOpen) this.refreshMenu();
  }

  /** Live view resolution: the camera's own setting, with eufy's choices for its model (the server's camera settings). */
  async loadResolution() {
    if (this.resLoading || this.res?.busy) return;
    this.resLoading = true;
    try {
      const { settings } = await api(`/api/devices/${enc(this.sn)}/settings`);
      const s = settings.find((x) => x.key === "liveResolution");
      if (!this.res?.busy) this.res = s ? { options: s.options, current: s.value, busy: false } : null;
    } catch {}
    this.resLoading = false;
    if (this.menuOpen) this.refreshMenu();
  }

  async setResolution(value) {
    const r = this.res;
    if (!r || r.busy || value === r.current) return;
    const prev = r.current;
    r.current = value; // shown at once; put back if the HomeBase refuses
    r.busy = true;
    try {
      await api(`/api/devices/${enc(this.sn)}/settings`, { key: "liveResolution", value });
      this.showHint(`Resolution: ${r.options.find((o) => o.value === value)?.label ?? value}`);
    } catch (e) {
      r.current = prev;
      this.message = `Couldn't change the resolution: ${e.message}`;
    }
    r.busy = false;
    if (this.menuOpen) this.refreshMenu();
  }

  toggleStats() {
    if (this.statsPanel) {
      this.statsPanel.close();
      this.statsPanel = null;
    } else this.statsPanel = new StatsPanel(this);
  }
}

function findSpec(node, depth = 0) {
  if (!node || typeof node !== "object" || depth > 6) return null;
  if (node.property === "nightVision" || node.accessor === "nightVision") return node;
  for (const v of Object.values(node)) {
    const hit = findSpec(v, depth + 1);
    if (hit) return hit;
  }
  return null;
}

// =========================================================================================================
// Downloading an event's clip: the server reads the recording from the HomeBase (or its cache) as an MP4, and the
// browser saves it as "<camera> event <yyyy-MM-dd HH.mm.ss>.mp4". Several can run; a row shows a spinner meanwhile.
// =========================================================================================================

const downloading = new Map(); // "sn/id" → promise
const dlKey = (sn, id) => `${sn}/${id}`;
export const clipDownloading = (sn, id) => downloading.has(dlKey(sn, id));

/** Download one event's clip. `onChange` runs when it starts and ends (to redraw a button). */
export function downloadClip(sn, e, cameraName, onChange) {
  const k = dlKey(sn, e.id);
  if (downloading.has(k)) return downloading.get(k);
  const name = `${String(cameraName || "camera").replace(/[<>:"/\\|?*\x00-\x1f]/g, "_").trim() || "camera"} event ${String(e.start ?? "").replace(/:/g, ".")}.mp4`;
  const closeNote = toast("Getting the clip from the HomeBase…", { timeout: 0 });
  const job = (async () => {
    try {
      const r = await fetch(`/api/devices/${encodeURIComponent(sn)}/events/${encodeURIComponent(e.id)}/video`);
      if (!r.ok) throw new Error((await r.json().catch(() => null))?.error ?? `HTTP ${r.status}`);
      const url = URL.createObjectURL(await r.blob());
      const a = h("a", { href: url, download: name, hidden: true });
      document.body.append(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
      closeNote();
      toast(`Downloaded ${name}`);
    } catch (err) {
      closeNote();
      toast(`Couldn't download the clip: ${err.message ?? err}`, { kind: "error" });
    } finally {
      downloading.delete(k);
      onChange?.();
    }
  })();
  downloading.set(k, job);
  onChange?.();
  return job;
}

/** A small download button for inside a row (a span: the row itself is a button). */
function downloadButton(sn, e, cameraName) {
  const b = h("span.ev-dl", { role: "button", tabindex: "0", title: "Download the clip", "aria-label": "Download the clip" });
  const draw = () => {
    const busy = clipDownloading(sn, e.id);
    b.classList.toggle("busy", busy);
    b.setAttribute("aria-busy", String(busy));
    b.replaceChildren(busy ? spinner("sm") : h("span", { html: icon("download") }));
  };
  const go = (ev) => {
    ev.preventDefault();
    ev.stopPropagation();
    if (!clipDownloading(sn, e.id)) downloadClip(sn, e, cameraName, () => b.isConnected && draw());
  };
  b.addEventListener("click", go);
  b.addEventListener("keydown", (ev) => (ev.key === "Enter" || ev.key === " ") && go(ev));
  draw();
  return b;
}

/** A row for an event: compact in the player's list; `rich` (the Events page) adds badges, the time span and more. */
export function eventRow(e, cameraName, onClick, { thumb = null, sn = null, rich = false } = {}) {
  const types = typesOf(e);
  const dur = Math.max(0, e.endSec - e.startSec);
  // The event's own picture from the HomeBase (loaded as the row comes into view), over the type tile; the tile
  // stays when there's no picture.
  const cam = e.sn ?? sn;
  const pic = cam ? h("img.ev-img", { alt: "", loading: "lazy", decoding: "async", draggable: false, src: `/api/devices/${encodeURIComponent(cam)}/events/${encodeURIComponent(e.id)}/thumb` }) : null;
  if (pic) {
    pic.addEventListener("load", () => {
      // Both lenses stacked (the S4): show the bottom, PTZ one.
      if (pic.naturalHeight > pic.naturalWidth * 0.9) pic.classList.add("dual");
      pic.classList.add("ready");
    }, { once: true });
    pic.addEventListener("error", () => pic.remove(), { once: true });
  }
  const tile = h("span.ev-thumb", { class: `t-${types[0]}` }, thumb ?? frag(icon(types[0])), pic, dur ? h("span.ev-dur", duration(dur)) : null);
  if (rich) {
    const ago = agoText(e.start);
    return h(
      "button.ev-row.rich",
      { type: "button", role: "listitem", dataset: { id: e.id, sn: e.sn ?? "" }, onclick: onClick },
      tile,
      h("span.ev-text",
        h("span.ev-badges",
          types.map((t) => h("span.ev-badge", { class: `t-${t}` }, h("span.ev-ic", { html: icon(t) }), EVENT_LABEL[t] ?? t)),
          // Who the HomeBase recognised (its face list's named people).
          (e.people ?? []).map((n) => h("span.ev-badge.ev-person", h("span.ev-ic", { html: icon("person") }), n)),
        ),
        cameraName ? h("span.ev-cam", h("span.ev-meta-ic", { html: icon("cams") }), cameraName) : null,
        h("span.ev-meta",
          h("span.ev-meta-ic", { html: icon("history") }),
          h("span", clock12(e.startSec, { seconds: true })),
          dur ? h("span.ev-sep", "·") : null,
          dur ? h("span", durationWords(dur)) : null,
        ),
      ),
      h("span.ev-side",
        h("span.ev-acts", h("span.ev-watch", h("span", { html: icon("play") }), "Watch"), cam ? downloadButton(cam, e, cameraName) : null),
        ago ? h("span.ev-ago", ago) : null,
      ),
    );
  }
  return h(
    "button.ev-row",
    { type: "button", role: "listitem", dataset: { id: e.id, sn: e.sn ?? "" }, onclick: onClick },
    tile,
    h("span.ev-text",
      h("span.ev-title", h("span.ev-icons", types.map((t) => h("span.ev-ic", { class: `t-${t}`, html: icon(t) }))), h("span.ev-types", [...types.map((t) => EVENT_LABEL[t] ?? t), ...(e.people ?? [])].join(" · "))),
      cameraName ? h("span.ev-cam", cameraName) : null,
      h("span.ev-time", h("span.ev-playing", { html: icon("play") }), clock12(e.startSec)),
    ),
  );
}

/** "36 s", "2 min 5 s", "1 h 3 min". */
function durationWords(s) {
  s = Math.round(s);
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min${s % 60 ? ` ${s % 60} s` : ""}`;
  return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
}

/** "just now", "12m ago", "3h ago", "yesterday", "5d ago" from a station-local "yyyy-MM-dd HH:mm:ss". */
function agoText(stamp) {
  const t = stamp ? new Date(String(stamp).replace(" ", "T")).getTime() : NaN;
  if (!Number.isFinite(t)) return null;
  const s = (Date.now() - t) / 1000;
  if (s < 0) return null;
  if (s < 90) return "just now";
  if (s < 3600) return `${Math.round(s / 60)}m ago`;
  if (s < 86400) return `${Math.round(s / 3600)}h ago`;
  const d = Math.round(s / 86400);
  return d === 1 ? "yesterday" : `${d}d ago`;
}

// =========================================================================================================
// Double-click skipping, like a video app's: double-click (or double-tap) either side of the picture to go back or
// forward 10 s; each further click on that side while it's showing adds 10 s more. One seek goes out once the
// clicks stop. The side shows a soft ripple with chevrons and the running total.
// =========================================================================================================

class TapSkip {
  constructor(onSkip, el) {
    this.onSkip = onSkip;
    this.el = el;
    this.side = 0;
    this.total = 0;
    this.lastAt = 0;
    this.lastClick = null;
  }
  click(side) {
    const now = performance.now();
    if (this.side === side && now - this.lastAt < 650) return this.tap(side);
    if (this.lastClick && this.lastClick.side === side && now - this.lastClick.t < 320) {
      this.lastClick = null;
      return this.tap(side);
    }
    this.lastClick = { side, t: now };
  }
  /** The arrow keys: the same ripple and running total. */
  key(seconds) {
    const side = Math.sign(seconds);
    if (this.side !== side) {
      this.flush();
      this.total = 0;
    }
    this.side = side;
    this.total += seconds;
    this.show();
  }
  tap(side) {
    if (this.side !== side) {
      this.flush();
      this.total = 0;
    }
    this.side = side;
    this.total += 10 * side;
    this.show();
  }
  show() {
    this.lastAt = performance.now();
    const box = this.side < 0 ? this.el.skipL : this.el.skipR;
    const other = this.side < 0 ? this.el.skipR : this.el.skipL;
    other.classList.remove("on");
    box.querySelector(".skip-n").textContent = `${Math.abs(this.total)} seconds`;
    box.classList.remove("pulse");
    void box.offsetWidth;
    box.classList.add("on", "pulse");
    clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.flush();
      setTimeout(() => {
        box.classList.remove("on");
        this.side = 0;
      }, 250);
    }, 650);
  }
  flush() {
    const t = this.total;
    this.total = 0;
    if (t) this.onSkip(t);
  }
}

// =========================================================================================================
// Pan / tilt (S4): a joystick button inside the picture's bottom-right that opens a see-through pad (arrows, home,
// presets 1–4 as picture tiles: click to go there, press and hold to save the current view into it), with the rest
// (turn speed, tracking switches, calibration, preset pictures) one click further. The zoom is a rail of its own
// above it. Turned away from home (as far as this browser knows), a Home button sits under the joystick.
// =========================================================================================================

/** The pad's preset tiles' pictures across player openings: sn → Map(slot → small JPEG data URL). */
const presetPics = new Map();

/** A preset's picture as a small JPEG data URL: small enough to keep in localStorage, so it shows at once next time. */
async function presetThumb(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`${res.status}`);
  const bmp = await createImageBitmap(await res.blob());
  const c = document.createElement("canvas");
  c.width = Math.min(192, bmp.width);
  c.height = Math.max(1, Math.round((bmp.height * c.width) / bmp.width));
  c.getContext("2d").drawImage(bmp, 0, 0, c.width, c.height);
  bmp.close?.();
  return c.toDataURL("image/jpeg", 0.75);
}

class PtzPanel {
  constructor(p) {
    this.p = p;
    this.box = p.el.ptzBox;
    this.wrap = p.el.ptzWrap;
    this.isOpen = false;
    this.moreOpen = false;
    this.presets = [];
    // The list was read. A read the camera didn't answer leaves it unknown, which is not "none saved": telling the
    // user to hold a preset then could get an occupied slot overwritten.
    this.presetsKnown = false;
    // The camera doesn't report its zoom: remember the last level set here, so reopening the player shows it.
    this.zoomValue = Number(prefs.get(`ptz-zoom:${this.sn}`, 1)) || 1;
    /** zoomValue was set this session (not just the value saved last time; the camera may have moved since). */
    this.zoomKnown = false;
    // Nor where it points: "away" follows the moves made here (kept per camera across visits); going home clears it.
    this.away = prefs.get(`ptz-away:${this.sn}`, false) === true;
    // The tiles' pictures: the last ones at once (this session's, else localStorage's), fresh ones once the pad opens.
    if (!presetPics.has(this.sn)) {
      const saved = prefs.get(`ptz-pics:${this.sn}`, null);
      presetPics.set(this.sn, new Map(saved && typeof saved === "object" ? Object.entries(saved).map(([k, v]) => [Number(k), v]) : []));
    }
    this.pics = presetPics.get(this.sn);
    this.tiles = [];
    this.lockUntil = 0;
    this.state = null;
    this.bindZoom();
    this.render();
  }

  bindZoom() {
    const el = this.p.el;
    el.pzIn.addEventListener("click", () => this.setZoom(this.zoomValue + 1));
    el.pzOut.addEventListener("click", () => this.setZoom(this.zoomValue - 1));
    el.pzLevel.addEventListener("click", () => this.setZoom(1));
    // The wheel over the rail steps too (one step per notch, not per pixel of a trackpad's glide).
    let acc = 0;
    el.pzRail.addEventListener("wheel", (e) => {
      e.preventDefault();
      e.stopPropagation();
      acc += e.deltaY;
      if (Math.abs(acc) < 60) return;
      this.setZoom(this.zoomValue + (acc < 0 ? 1 : -1));
      acc = 0;
    }, { passive: false });
    this.syncZoom();
  }

  /** The zoom rail is up: live on the S4 with the PTZ lens in view. */
  zoomShown() {
    return !this.p.el.pzRail.hidden && !this.wrap.hidden;
  }

  get sn() {
    return this.p.sn;
  }

  async load() {
    try {
      const s = await api(`/api/devices/${enc(this.sn)}/ptz`);
      if (this.p.closed) return;
      this.state = s;
      this.aimOk = !!s.aim;
      this.presets = s.presets ?? [];
      this.presetsKnown = Array.isArray(s.presets);
      this.render();
      this.p.aim.update();
    } catch (e) {
      this.loadError = e.message;
      this.render();
    }
  }

  sync(show) {
    setHidden(this.wrap, !show);
    setHidden(this.p.el.pzRail, !(show && this.state && this.state.zoom !== false && this.p.ptzOnScreen()));
    if (!show && this.isOpen) this.stopRepeat();
  }

  close() {
    this.stopRepeat();
    clearTimeout(this.zoomTimer);
  }

  msg(text) {
    this.message = text;
    const m = this.box.querySelector(".ptz-msg");
    if (m) m.textContent = text ?? "";
    clearTimeout(this.msgTimer);
    if (text) this.msgTimer = setTimeout(() => this.msg(null), 6000);
  }

  async act(body, label) {
    // The S4 applies a preset save a few seconds late: moving before then saves the NEW position.
    const moves = body.op === "move" || body.op === "aim" || (body.op === "preset" && body.verb !== "delete");
    if (moves && Date.now() < this.lockUntil) {
      this.msg(`Hold still: the camera is ${this.lockReason ?? "busy"} (${Math.ceil((this.lockUntil - Date.now()) / 1000)} s)…`);
      throw new Error("locked");
    }
    try {
      const r = await api(`/api/devices/${enc(this.sn)}/ptz`, body);
      if (label) this.msg(label);
      if (body.op === "move" || body.op === "aim") this.markAway(true);
      return r;
    } catch (e) {
      this.msg(e.message);
      throw e;
    }
  }

  // Step size shrinks with zoom (the camera divides its turn by it); `fine` makes it a third of that.
  move(dir, fine = false) {
    const zoom = Math.max(1, this.zoomValue || 1) * (fine ? 3 : 1);
    if (this.moving) return; // never queue steps behind an unanswered one
    this.moving = true;
    return this.act({ op: "move", dir, zoom })
      .catch(() => this.stopRepeat())
      .finally(() => (this.moving = false));
  }

  // One step per press; holding repeats. Each step is a sizeable turn, so the repeat is slow.
  startRepeat(dir, btn, fine) {
    this.stopRepeat();
    btn.classList.add("busy");
    this.move(dir, fine);
    this.repeat = { btn, timer: setInterval(() => this.move(dir, fine), 900) };
  }
  stopRepeat() {
    if (!this.repeat) return;
    clearInterval(this.repeat.timer);
    this.repeat.btn.classList.remove("busy");
    this.repeat = null;
  }

  homeId() {
    return (this.presets.find((x) => x.enable && x.isdefault) ?? this.presets.find((x) => x.enable))?.id;
  }

  /** Home: the pad's home button, H, or the Home button under the joystick (the pad closed). */
  async home() {
    if (!this.presetsKnown) await this.retryPresets(); // never read: ask again rather than guess
    const id = this.homeId();
    if (id === undefined) return this.say(this.presetsKnown ? "No home position saved yet: hold a preset to save one." : "Couldn't read the presets from the camera. Try again in a moment.");
    this.preview(id, true);
  }

  /** A message where it can be seen: in the pad, or over the picture while the pad is closed. */
  say(text) {
    this.msg(text);
    if (!this.isOpen && text) this.p.showHint(text);
  }

  /**
   * The lens turned away from home, or back: remembered per camera (the camera can't be asked), and shown as the
   * Home button under the joystick.
   */
  markAway(away) {
    if (this.away === away) return;
    this.away = away;
    prefs.set(`ptz-away:${this.sn}`, away);
    if (!this.isOpen) this.render();
  }

  /** Go to a preset ("preview" moves; never "goto", which overwrites the slot on the S4). `home`: it's the way home. */
  async preview(id, home = false) {
    const p = this.presets.find((x) => x.id === id);
    if (this.presets.length && !p?.enable) return this.msg(`Preset ${id + 1} is empty. Press and hold it to save this view there.`);
    clearTimeout(this.zoomTimer);
    // The preview only turns the lens; the zoom stays where it was. Set the one the preset was saved with, first and
    // only when it changes: a zoom command sent while the lens turns stops the turn.
    const z = Math.max(1, Math.min(8, Number(p?.zoom) || 1));
    if (Date.now() < this.lockUntil) return this.act({ op: "preset", verb: "preview", id }).catch(() => this.say(this.message)); // says why
    if (!this.zoomKnown || this.zoomValue !== z) {
      await this.act({ op: "zoom", value: z }).catch(() => {});
      await new Promise((r) => setTimeout(r, 300));
    }
    const label = home ? "Going home…" : `Moving to preset ${id + 1}…`;
    const moved = await this.act({ op: "preset", verb: "preview", id }, label).then(() => true, () => false);
    if (moved) this.markAway(!home);
    else this.say(this.message);
    this.zoomValue = z;
    this.zoomKnown = true;
    prefs.set(`ptz-zoom:${this.sn}`, z);
    this.syncZoom();
  }

  /** Save the current view into slot `id` (the user's press-and-hold). */
  async save(id, btn) {
    btn.classList.remove("saved", "failed");
    btn.classList.add("saving");
    try {
      await this.act({ op: "preset", verb: "save", id });
      btn.classList.replace("saving", "saved");
      this.lockUntil = Date.now() + 10_000;
      this.lockReason = "still storing the preset";
      this.msg(`Saved as preset ${id + 1}. Hold still for a few seconds while the camera stores it.`);
      btn.classList.remove("empty");
      // The camera stores the slot's picture with it: read the new one shortly (a read, not a move).
      setTimeout(() => this.loadPictures([id]), 2000);
      setTimeout(() => this.refreshPresets(), 12_000);
    } catch {
      btn.classList.replace("saving", "failed");
    }
    setTimeout(() => btn.classList.remove("saved", "failed", "saving"), 2500);
  }

  async refreshPresets() {
    if (this.p.closed) return;
    try {
      const list = (await api(`/api/devices/${enc(this.sn)}/ptz`)).presets;
      if (this.p.closed || !Array.isArray(list)) return; // unread again: keep what was known
      this.presets = list;
      this.presetsKnown = true;
      this.presetBust = Date.now(); // the pictures may have changed (a save, a delete): read them again
      this.prunePics();
      this.render();
    } catch {}
  }

  /** The list again after a read that failed; one read at a time (each is a query to the camera). */
  retryPresets() {
    return (this.presetRetry ??= this.refreshPresets().finally(() => (this.presetRetry = null)));
  }

  // ---- the pad's preset tiles' pictures ----

  /** Once per visit, when the pad first opens and the slots are known: each used slot's picture, fresh. */
  maybeLoadPictures() {
    if (this.picsAsked || !this.isOpen || !this.presets.length) return;
    this.picsAsked = true;
    this.prunePics();
    this.loadPictures(this.presets.filter((x) => x.enable && x.id < 4).map((x) => x.id));
  }

  /** Forget the pictures of slots that are empty now. */
  prunePics() {
    if (!this.presets.length) return;
    let changed = false;
    for (const i of [...this.pics.keys()]) {
      if (!this.presets.find((x) => x.id === i)?.enable) changed = this.pics.delete(i) || changed;
    }
    if (changed) this.savePics();
  }

  savePics() {
    prefs.set(`ptz-pics:${this.sn}`, Object.fromEntries(this.pics));
  }

  /** Read slots' pictures one after another (each is a query and a notify on the HomeBase session), never at once. */
  async loadPictures(ids) {
    this.picQueue = [...new Set([...(this.picQueue ?? []), ...ids])];
    if (this.picBusy) return;
    this.picBusy = true;
    try {
      while (this.picQueue.length && !this.p.closed) {
        const i = this.picQueue.shift();
        const url = await presetThumb(`/api/devices/${enc(this.sn)}/ptz/preset/${i}/image?t=${Date.now()}`).catch(() => null);
        if (!url || this.p.closed) continue;
        this.pics.set(i, url);
        this.savePics();
        this.paintTile(i);
      }
    } finally {
      this.picBusy = false;
    }
  }

  paintTile(i) {
    const b = this.tiles[i];
    if (!b) return;
    const url = !b.classList.contains("empty") && this.pics.get(i);
    b.style.backgroundImage = url ? `url("${url}")` : "";
    b.classList.toggle("pic", !!url);
  }

  setZoom(v) {
    v = Math.max(1, Math.min(8, Math.round(v)));
    this.zoomValue = v;
    this.zoomKnown = true;
    prefs.set(`ptz-zoom:${this.sn}`, v);
    this.syncZoom();
    clearTimeout(this.zoomTimer);
    this.zoomTimer = setTimeout(() => this.act({ op: "zoom", value: v }).catch(() => {}), 150);
  }
  syncZoom() {
    const el = this.p.el;
    el.pzLevel.textContent = `${this.zoomValue}×`;
    el.pzLevel.disabled = this.zoomValue <= 1;
    el.pzIn.disabled = this.zoomValue >= 8;
    el.pzOut.disabled = this.zoomValue <= 1;
    el.pzRail.classList.toggle("zoomed", this.zoomValue > 1);
  }

  // The camera sets "home" to the preset it is parked on, so park there first.
  async setHome(p) {
    try {
      await this.act({ op: "preset", verb: "preview", id: p.id }, `Moving to preset ${p.id + 1} to make it home…`);
      await sleep(4000);
      await this.act({ op: "preset", verb: "setDefault", id: p.id }, `Preset ${p.id + 1} is now home.`);
      this.markAway(false); // parked on the new home
      setTimeout(() => this.refreshPresets(), 1500);
    } catch {}
  }

  // Two clicks to delete (no browser confirm dialog).
  async remove(p, btn) {
    if (this.armedDelete !== p.id) {
      this.armedDelete = p.id;
      btn.classList.add("armed");
      btn.title = "Click again to delete";
      setTimeout(() => {
        if (this.armedDelete === p.id) {
          this.armedDelete = null;
          btn.classList.remove("armed");
          btn.title = "Delete preset";
        }
      }, 3000);
      return;
    }
    this.armedDelete = null;
    await this.act({ op: "preset", verb: "delete", id: p.id }, `Deleted preset ${p.id + 1}.`).catch(() => {});
    setTimeout(() => this.refreshPresets(), 1500);
  }

  async setDual(name, value, box) {
    box.disabled = true;
    const label = name === "tracking" ? "Auto-tracking" : "Bullet → PTZ linkage";
    try {
      const s = await api(`/api/devices/${enc(this.sn)}/ptz`, { op: name, value });
      this.state = { ...this.state, ...s };
      this.msg(`${label} ${value ? "on" : "off"}.`);
    } catch (e) {
      box.checked = !value;
      this.msg(`${label}: ${e.message}`);
    }
    box.disabled = false;
  }

  // Two clicks (no browser dialog); the camera sweeps for up to a minute and moves are blocked meanwhile.
  async calibrate(btn) {
    if (!this.calArmed) {
      btn.querySelector("span").textContent = "Click again to calibrate";
      this.calArmed = setTimeout(() => {
        this.calArmed = null;
        btn.querySelector("span").textContent = "Calibrate pan/tilt";
      }, 4000);
      return;
    }
    clearTimeout(this.calArmed);
    this.calArmed = null;
    btn.disabled = true;
    btn.querySelector("span").textContent = "Calibrating…";
    this.lockUntil = Date.now() + 75_000;
    this.lockReason = "calibrating";
    this.msg("Calibrating: the camera sweeps its motors for up to a minute…");
    try {
      const r = await api(`/api/devices/${enc(this.sn)}/ptz`, { op: "calibrate" });
      this.msg(r.calibrated ? `Calibration done (${Math.round(r.ms / 1000)} s).` : `Calibration finished with code ${r.errorInfo}.`);
    } catch (e) {
      this.msg(`Calibration: ${e.message}`);
    } finally {
      this.lockUntil = 0;
      btn.disabled = false;
      btn.querySelector("span").textContent = "Calibrate pan/tilt";
    }
  }

  render() {
    this.stopRepeat(); // the held arrow is about to be replaced: its pointerup may never come
    const box = this.box;
    if (!this.isOpen) {
      box.className = "pl-ptz closed";
      const fab = h("button.ptz-fab", { type: "button", title: "Pan and tilt", "aria-label": "Pan and tilt", html: icon("joystick"), onclick: () => {
        this.isOpen = true;
        this.render();
        if (!this.presetsKnown) this.retryPresets(); // the first read failed: the tiles need it
      } });
      // Turned away from home (from here): one click takes it back.
      const home = this.away ? h("button.ptz-fab.ptz-home", { type: "button", title: "Back to the home position", "aria-label": "Back to the home position", html: icon("home"), onclick: () => this.home() }) : null;
      box.replaceChildren(fab, ...(home ? [home] : []));
      return;
    }
    box.className = "pl-ptz open";
    const pad = h("div.ptz-pad", { "aria-label": "Pan and tilt" });
    const dirBtn = (dir, label) => {
      const b = h("button.pad-btn", { type: "button", title: `${label} (arrow keys · Shift for a small step)`, "aria-label": label, html: icon(dir) });
      b.addEventListener("pointerdown", (e) => {
        e.preventDefault();
        b.setPointerCapture(e.pointerId);
        this.startRepeat(dir, b, e.shiftKey);
      });
      for (const ev of ["pointerup", "pointercancel", "lostpointercapture"]) b.addEventListener(ev, () => this.stopRepeat());
      return b;
    };
    pad.append(
      h("span"), dirBtn("up", "Tilt up"), h("span"),
      dirBtn("left", "Pan left"),
      h("button.pad-btn.home", { type: "button", title: "Home position (H)", "aria-label": "Home", html: icon("home"), onclick: () => this.home() }),
      dirBtn("right", "Pan right"),
      h("span"), dirBtn("down", "Tilt down"), h("span"),
    );
    const presets = h("div.ptz-presets", h("div.ptz-cap", "Presets · hold to save"));
    // A 2×2 grid of tiles, each the slot's picture (the last one kept shows at once; fresh ones come in behind).
    const row = h("div.preset-row");
    this.tiles = [];
    for (let i = 0; i < 4; i++) {
      const p = this.presets.find((x) => x.id === i);
      const empty = this.presets.length ? !p?.enable : !this.pics.has(i);
      const b = h("button.preset-chip", { type: "button", class: empty ? "empty" : "", title: `Preset ${i + 1}: click to go there, press and hold to save this view`, "aria-label": `Preset ${i + 1}` }, h("span.n", String(i + 1)), h("span.none", "Empty"), h("span.ok", { html: icon("check") }), spinner("sm"));
      this.tiles[i] = b;
      this.paintTile(i);
      let timer = null;
      let held = false;
      b.addEventListener("pointerdown", (e) => {
        if (e.button > 0) return;
        held = false;
        b.classList.add("pressing");
        timer = setTimeout(() => {
          held = true;
          b.classList.remove("pressing");
          navigator.vibrate?.(20);
          this.save(i, b);
        }, 650);
      });
      const cancel = () => {
        clearTimeout(timer);
        b.classList.remove("pressing");
      };
      b.addEventListener("pointerup", () => {
        cancel();
        if (!held) this.preview(i);
      });
      b.addEventListener("pointerleave", cancel);
      b.addEventListener("pointercancel", cancel);
      b.addEventListener("contextmenu", (e) => e.preventDefault());
      row.append(b);
    }
    presets.append(row);
    const head = h(
      "div.ptz-top",
      h("button.ptz-more", { type: "button", "aria-expanded": String(this.moreOpen), onclick: () => {
        this.moreOpen = !this.moreOpen;
        this.render();
      }, html: `${icon(this.moreOpen ? "down" : "up")}<span>${this.moreOpen ? "Less" : "More"}</span>` }),
      h("button.ptz-x", { type: "button", title: "Hide pan and tilt", "aria-label": "Hide pan and tilt", html: icon("close"), onclick: () => {
        this.isOpen = false;
        this.stopRepeat();
        this.render();
      } }),
    );
    const main = h("div.ptz-main", pad, presets);
    const kids = [head, main];
    if (this.moreOpen) kids.push(this.renderMore());
    kids.push(h("div.ptz-msg", this.message ?? this.loadError ?? ""));
    box.replaceChildren(...kids);
    this.maybeLoadPictures();
  }

  renderMore() {
    const s = this.state ?? {};
    const more = h("div.ptz-extra");
    const speeds = [[1, "Slow"], [3, "Mid"], [5, "Fast"]];
    more.append(h("div.ptz-sec", h("div.ptz-cap", ic("gauge"), "Turn speed"), h("div.seg", speeds.map(([v, label]) => h("button", { type: "button", class: s.speed === v ? "on" : "", onclick: () => {
      this.act({ op: "speed", value: v }, `Turn speed: ${label}.`).then(() => {
        this.state = { ...this.state, speed: v };
        this.render();
      }, () => {});
    } }, label)))));
    if (s.tracking && s.linkage) {
      const sw = (name, label, tip, iconName) => {
        const box = h("input", { type: "checkbox", checked: !!s[name].value });
        box.addEventListener("change", () => this.setDual(name, box.checked, box));
        return h("label.switch-row", { title: tip + (s[name].source === "default" ? " (showing eufy's default; the camera doesn't report it)" : "") }, iconName && ic(iconName), box, h("span.switch-ui"), h("span", label));
      };
      more.append(h("div.ptz-sec", h("div.ptz-cap", ic("track"), "Tracking"), sw("tracking", "Auto-tracking", "The PTZ follows a person it detects on its own", "track"), sw("linkage", "Bullet → PTZ linkage", "The PTZ turns to whatever the wide (bullet) lens detects", "linkage")));
      const cal = h("button.ghost-btn", { type: "button", title: "Re-home the pan/tilt motors (the camera sweeps for up to a minute)", html: `${icon("wrench")}<span>Calibrate pan/tilt</span>` });
      cal.addEventListener("click", () => this.calibrate(cal));
      more.append(h("div.ptz-sec", cal));
    }
    const saved = this.presets.filter((x) => x.enable);
    if (saved.length) {
      // (Not a new stamp per render: each picture is a read from the camera, and the panel re-renders on any click.
      // The pad's tiles have most of them already: those are used, not read again.)
      const bust = (this.presetBust ??= Date.now());
      const gal = h("div.preset-gallery");
      for (const pr of saved) {
        const del = h("button.mini", { type: "button", title: "Delete preset", "aria-label": `Delete preset ${pr.id + 1}`, html: icon("trash") });
        del.addEventListener("click", () => this.remove(pr, del));
        gal.append(h("div.preset-card",
          h("button.preset-shot", { type: "button", title: `Go to preset ${pr.id + 1}`, style: { backgroundImage: `url("${this.pics.get(pr.id) ?? `/api/devices/${enc(this.sn)}/ptz/preset/${pr.id}/image?t=${bust}`}")` }, onclick: () => this.preview(pr.id) }),
          h("div.preset-bar", h("span.n", `#${pr.id + 1}`), pr.isdefault ? h("span.home-tag", "home") : h("button.mini", { type: "button", title: "Make this the home position", "aria-label": "Make home", html: icon("home"), onclick: () => this.setHome(pr) }), del),
        ));
      }
      more.append(h("div.ptz-sec", h("div.ptz-cap", ic("bookmark"), "Saved views"), gal));
    }
    return more;
  }
}

// =========================================================================================================
// The aim crosshair ("go anywhere") on the wide lens: drag it onto something and let go, and the PTZ lens turns to
// it. Coordinates sent are 0..1 of the wide image. Controls it passes over fade nearly out.
// =========================================================================================================

class Aim {
  constructor(p) {
    this.p = p;
    this.el = p.el.aim;
    this.pos = { x: 0.5, y: 0.5 };
    this.dragging = false;
    this.restyle();
    this.el.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      e.stopPropagation();
      this.dragging = true;
      this.el.classList.add("dragging");
      this.el.setPointerCapture(e.pointerId);
    });
    this.el.addEventListener("pointermove", (e) => {
      if (!this.dragging) return;
      const q = this.toWide(e.clientX, e.clientY, true);
      if (q) {
        this.pos = q;
        this.update();
      }
    });
    const end = (e) => {
      if (!this.dragging) return;
      this.dragging = false;
      this.el.classList.remove("dragging");
      if (e.type === "pointerup") this.go();
    };
    this.el.addEventListener("pointerup", end);
    this.el.addEventListener("pointercancel", end);
    const ro = new ResizeObserver(() => this.update());
    ro.observe(p.el.stage);
    const iv = setInterval(() => !this.dragging && this.update(), 500); // frame size changes
    p.disposers.push(() => {
      ro.disconnect();
      clearInterval(iv);
    });
  }

  restyle() {
    this.el.innerHTML = crosshairSvg(this.p.crosshair) + '<span class="aim-pulse"></span>';
    this.update();
  }

  media() {
    const s = this.p.surface;
    return s === "mse" ? this.p.el.liveVideo : this.p.el.canvas;
  }

  enabled() {
    const p = this.p;
    return p.tab === "live" && hasPtz(p.device) && p.ptz?.aimOk && p.crosshair !== "OFF" && !!this.wideRect();
  }

  /**
   * The wide lens's on-screen rectangle, relative to the stage, or null when it isn't on screen as a whole picture.
   * A stacked frame (both lenses): its top half, or all of it cropped to the wide lens. A single-lens live stream:
   * the whole picture for the wide lens and for picture-in-picture with the wide lens main (the PTZ inset in its
   * corner is refused by toWide); none for the PTZ lens, PTZ-main picture-in-picture, or "both" before the stacked
   * picture has arrived (which lens it is isn't known then).
   */
  wideRect() {
    const p = this.p;
    const el = this.media();
    const stacked = p.isDual();
    const view = stacked ? p.cropView() : p.lens;
    if (stacked ? view === "ptz" : view !== "wide" && view !== "pip") return null;
    let iw;
    let ih;
    if (el.tagName === "CANVAS") {
      iw = el.width;
      ih = el.height; // already cropped to the chosen lens
      if (!p.frames?.frameW) return null;
    } else {
      iw = el.videoWidth;
      ih = el.videoHeight / (stacked && view !== "both" ? 2 : 1);
    }
    if (!iw || !ih) return null;
    // From the layout box and the zoom's own numbers, not getBoundingClientRect(): mid-way through a zoom
    // animation the DOM still reports the old box, and the crosshair would lag behind the picture.
    const zm = this.p.zoom;
    const z = zm.z > 1.001 ? zm.z : 1;
    const r = { left: el.offsetLeft + (z > 1 ? zm.tx : 0), top: el.offsetTop + (z > 1 ? zm.ty : 0), width: el.offsetWidth * z, height: el.offsetHeight * z };
    const scale = Math.min(r.width / iw, r.height / ih); // object-fit: contain
    const w = iw * scale;
    const hh = ih * scale;
    const left = r.left + (r.width - w) / 2;
    const top = r.top + (r.height - hh) / 2;
    return view === "both" ? { left, top, width: w, height: hh / 2 } : { left, top, width: w, height: hh };
  }

  update(animate = false) {
    const el = this.el;
    el.style.transition = animate ? "left 340ms cubic-bezier(.25,.8,.25,1), top 340ms cubic-bezier(.25,.8,.25,1)" : "none";
    const on = this.enabled();
    const rect = on ? this.wideRect() : null;
    setHidden(el, !rect);
    this.p.el.stage.classList.toggle("aiming", !!rect);
    if (!rect) return this.fade(null);
    el.style.left = `${rect.left + this.pos.x * rect.width}px`;
    el.style.top = `${rect.top + this.pos.y * rect.height}px`;
    this.fade(el.getBoundingClientRect());
  }

  /** Controls under the crosshair fade almost out, so you can see what you're aiming at. */
  fade(r) {
    const inset = r ? r.width * 0.25 : 0;
    const c = r ? { l: r.left + inset, t: r.top + inset, r: r.right - inset, b: r.bottom - inset } : null;
    for (const n of this.p.el.root.querySelectorAll(".fadeable")) {
      if (n.hidden) continue;
      let over = false;
      if (c) {
        const b = n.getBoundingClientRect();
        over = b.width > 0 && c.l < b.right && c.r > b.left && c.t < b.bottom && c.b > b.top;
      }
      n.classList.toggle("under-aim", over);
    }
  }

  // Client coordinates → 0..1 in the wide image; null when outside it.
  toWide(clientX, clientY, clamp) {
    const rect = this.wideRect();
    if (!rect) return null;
    const s = this.p.el.stage.getBoundingClientRect();
    let x = (clientX - s.left - rect.left) / rect.width;
    let y = (clientY - s.top - rect.top) / rect.height;
    if (clamp) {
      x = Math.min(1, Math.max(0, x));
      y = Math.min(1, Math.max(0, y));
    } else if (x < 0 || x > 1 || y < 0 || y > 1 || this.inInset(x, y)) return null;
    return { x, y };
  }

  /** Picture-in-picture, wide main: (x, y) falls on the PTZ inset, not on the wide lens. */
  inInset(x, y) {
    return this.p.lens === "pip" && !this.p.isDual() && x >= PIP_INSET.x0 && y >= PIP_INSET.y0;
  }

  async go() {
    const { x, y } = this.pos;
    if (this.inInset(x, y)) return this.p.showHint("That's the PTZ inset: aim at the wide picture around it");
    const pulse = this.el.querySelector(".aim-pulse");
    pulse?.classList.remove("go");
    void pulse?.offsetWidth;
    pulse?.classList.add("go");
    navigator.vibrate?.(15);
    await this.p.ptz.act({ op: "aim", x, y }, "Aiming the PTZ lens there…").catch(() => {});
  }
}

// =========================================================================================================
// Digital zoom on the picture: scroll to zoom around the pointer, drag to pan, 0 (or the badge) to reset.
// =========================================================================================================

class Zoom {
  constructor(p) {
    this.p = p;
    this.z = 1;
    this.tx = 0;
    this.ty = 0;
    this.drag = null;
    this.suppressClick = false;
    this.MAX = 8;
    const stage = p.el.stage;
    stage.addEventListener(
      "wheel",
      (e) => {
        if (e.target.closest(".pl-ptzwrap, .pl-stats, .pl-menu")) return;
        if (!this.visible()) return;
        e.preventDefault();
        const px = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 400 : 1;
        const k = e.ctrlKey ? 0.01 : 0.0025; // trackpad pinch arrives as ctrl+wheel
        this.zoomAt(e.clientX, e.clientY, this.z * Math.exp(-e.deltaY * px * k), Math.abs(e.deltaY * px) >= 50);
      },
      { passive: false },
    );
    stage.addEventListener("pointerdown", (e) => {
      this.suppressClick = false;
      if (this.z <= 1.001 || e.button !== 0 || e.target.closest(".aim, .zoom-badge, .pl-ptzwrap, .pl-stats, button")) return;
      this.drag = { x: e.clientX, y: e.clientY, tx: this.tx, ty: this.ty, moved: false, id: e.pointerId };
    });
    stage.addEventListener("pointermove", (e) => {
      const d = this.drag;
      if (!d || e.pointerId !== d.id) return;
      if (!d.moved && Math.hypot(e.clientX - d.x, e.clientY - d.y) < 4) return;
      if (!d.moved) stage.setPointerCapture(e.pointerId);
      d.moved = true;
      stage.classList.add("panning");
      this.tx = d.tx + (e.clientX - d.x);
      this.ty = d.ty + (e.clientY - d.y);
      this.apply(false);
    });
    const endPan = () => {
      if (!this.drag) return;
      this.suppressClick = this.drag.moved; // a pan isn't a click
      this.drag = null;
      stage.classList.remove("panning");
    };
    stage.addEventListener("pointerup", endPan, true);
    stage.addEventListener("pointercancel", endPan, true);
    const ro = new ResizeObserver(() => this.z > 1.001 && this.apply(false));
    ro.observe(stage);
    p.disposers.push(() => ro.disconnect());
  }

  media() {
    const el = this.p.el;
    return [el.canvas, el.liveVideo, el.clipVideo];
  }

  visible() {
    const el = this.p.el;
    return this.p.surface === "mse" ? el.liveVideo : this.p.surface === "clip" ? el.clipVideo : el.canvas;
  }

  apply(animate = false) {
    const el = this.visible();
    if (el) {
      const w = el.offsetWidth;
      const hh = el.offsetHeight;
      this.tx = Math.min(0, Math.max(w - w * this.z, this.tx));
      this.ty = Math.min(0, Math.max(hh - hh * this.z, this.ty));
    }
    const t = this.z > 1.001 ? `translate(${this.tx}px, ${this.ty}px) scale(${this.z})` : "";
    for (const m of this.media()) {
      m.style.transition = animate && !reducedMotion() ? "transform 110ms ease-out" : "none";
      m.style.transform = t;
    }
    const on = this.z > 1.001;
    const els = this.p.el;
    els.stage.classList.toggle("zoomed", on);
    setHidden(els.zoomBadge, !on);
    if (on) els.zoomBadge.querySelector(".zoom-level").textContent = `${this.z.toFixed(1)}×`;
    this.p.aim?.update(animate);
  }

  /** Zoom to `nz`, keeping the point under (clientX, clientY) where it is. */
  zoomAt(clientX, clientY, nz, animate) {
    const el = this.visible();
    if (!el) return;
    nz = Math.min(this.MAX, Math.max(1, nz));
    const s = this.p.el.stage.getBoundingClientRect();
    const ox = clientX - s.left - el.offsetLeft;
    const oy = clientY - s.top - el.offsetTop;
    this.tx = ox - (ox - this.tx) * (nz / this.z);
    this.ty = oy - (oy - this.ty) * (nz / this.z);
    this.z = nz;
    if (nz <= 1.001) this.tx = this.ty = 0;
    this.apply(animate);
  }

  reset(animate = false) {
    this.z = 1;
    this.tx = this.ty = 0;
    this.drag = null;
    this.apply(animate);
  }
}

// =========================================================================================================
// Stream numbers: how the HomeBase is reached, the stream's data rate, buffer and frame rate (with the last minute
// of each as a graph), stalls, and the sound. Opened from the route badge (or the menu).
// =========================================================================================================

class StatsPanel {
  constructor(p) {
    this.p = p;
    this.box = p.el.statsBox;
    this.n = 120;
    this.rate = new Float32Array(this.n);
    this.buffer = new Float32Array(this.n);
    this.fps = new Float32Array(this.n);
    this.audioQ = new Float32Array(this.n);
    this.count = 0;
    this.window = [];
    this.body = h("div.stats-body");
    this.box.replaceChildren(
      h("div.stats-head", h("strong", "Connection"), h("button.icon-btn.sm", { type: "button", "aria-label": "Close", title: "Close", html: icon("close"), onclick: () => p.toggleStats() })),
      this.body,
    );
    setHidden(this.box, false);
    this.tick();
    this.timer = setInterval(() => this.tick(), 500);
  }

  close() {
    clearInterval(this.timer);
    setHidden(this.box, true);
    this.box.replaceChildren();
  }

  tick() {
    const p = this.p;
    const live = p.tab === "live";
    const f = p.frames;
    const useMse = live && p.liveMode === "compatible";
    const clip = p.mode === "clip" && p.surface === "clip";
    const v = p.el.clipVideo;
    // data rate over a rolling 2 s (the stream comes in bursts)
    const bytes = useMse ? p.mse.rxBytes : f?.rxBytes ?? 0;
    const now = performance.now();
    if (this.lastBytes != null && bytes < this.lastBytes) this.window = [];
    this.lastBytes = bytes;
    this.window.push([now, bytes]);
    while (this.window.length > 5) this.window.shift();
    const [t0, b0] = this.window[0];
    const kbps = now > t0 ? ((bytes - b0) * 8) / 1000 / ((now - t0) / 1000) : 0;
    const buf = useMse ? p.mse.bufferMs() : clip ? (v.buffered.length ? Math.max(0, (v.buffered.end(v.buffered.length - 1) - v.currentTime) * 1000) : 0) : Math.round(f?.jitter ?? 0);
    const fps = useMse ? p.mse.fps() : clip ? 0 : f?.fps() ?? 0;
    const aq = useMse || clip ? 0 : f?.audioQueueMs() ?? 0;
    const i = this.count % this.n;
    this.rate[i] = clip ? 0 : kbps;
    this.buffer[i] = buf;
    this.fps[i] = fps;
    this.audioQ[i] = aq;
    this.count++;

    const route = routeOf(p.device);
    const st = stationOf(p.device);
    const [path, tint] = route === "local"
      ? [`Local network · the server reaches the HomeBase at ${st?.properties?.ipAddress ?? "its LAN address"}`, "local"]
      : route === "remote" ? ["Over the internet", "remote"] : ["HomeBase not connected", ""];
    const lines = [];
    const line = (k, val) => lines.push(h("div.stat-line", h("span", k), h("span", val)));
    const kind = live ? (useMse ? "Live · compatible (MSE)" : "Live · low latency (WebCodecs)") : p.mode === "cont" ? `24/7 recording${p.speed !== 1 ? ` · ${p.speed}×` : ""}` : p.mode === "clip" ? "Event clip" : "—";
    line("Stream", kind);
    if (clip) {
      line("Video", v.videoWidth ? `${v.videoWidth}×${v.videoHeight}` : "—");
      line("Buffered ahead", `${(buf / 1000).toFixed(1)} s`);
    } else if (useMse) {
      const vv = p.el.liveVideo;
      line("Video", vv.videoWidth ? `${vv.videoWidth}×${vv.videoHeight} · ${fps.toFixed(0)} fps` : "—");
      line("Codecs", [p.mse.codecs?.video, p.mse.codecs?.audio].filter(Boolean).join(", ") || "—");
      line("First frame", p.mse.firstFrameMs ? `${Math.round(p.mse.firstFrameMs)} ms` : "—");
    } else if (f) {
      line("Video", f.frameW ? `${f.frameW}×${f.frameH} · ${fps.toFixed(0)} fps` : "—");
      line("Decoder", f.decoderConfig?.codec ?? "—");
      line("First frame", f.firstFrameMs ? `${Math.round(f.firstFrameMs)} ms` : "—");
      if (live) line("Behind the HomeBase", f.stats.delays.length ? `${f.delayMs()} ms` : "—");
      line("Dropped frames", String(f.stats.dropped));
      const s = f.stats;
      line("Stalls", s.stalls ? `${s.stalls} · longest ${(s.longestStall / 1000).toFixed(1)} s · last ${Math.round((Date.now() - s.lastStallAt) / 1000)} s ago` : "none");
      const quiet = f.lastVideoAt ? performance.now() - f.lastVideoAt : 0;
      if (quiet > 1000 && f.phase === "playing" && !f.paused) line("No video for", `${(quiet / 1000).toFixed(1)} s`);
    }
    const graphs = [];
    if (!clip) graphs.push(this.graph("Data rate", kbps >= 1000 ? `${(kbps / 1000).toFixed(1)} Mbit/s` : `${kbps.toFixed(0)} kbit/s`, this.rate, "#3DC8FF"));
    graphs.push(this.graph(clip ? "Buffered ahead" : "Buffer", `${Math.round(buf)} ms`, this.buffer, "#39FF88"));
    if (!clip) graphs.push(this.graph("Frame rate", `${fps.toFixed(0)} fps`, this.fps, "#FFC145"));
    const audio = [];
    const ai = f?.audioInfo;
    if (!useMse && !clip && ai) {
      audio.push(h("div.stats-sub", "Audio"));
      audio.push(h("div.stat-line", h("span", "Format"), h("span", `${ai.codec} · ${ai.rate / 1000} kHz · mono${p.muted ? " · muted" : ""}`)));
      audio.push(h("div.stat-line", h("span", "Queue"), h("span", p.muted ? "— (muted)" : `${aq} ms`)));
      if (!p.muted) audio.push(this.graph("Sound queued", `${aq} ms`, this.audioQ, "#B98CFF"));
    } else if (useMse) {
      audio.push(h("div.stats-sub", "Audio"));
      audio.push(h("div.stat-line", h("span", "Track"), h("span", p.mse.hasAudio ? `${p.mse.codecs?.audio ?? "yes"}${p.muted ? " · muted" : ""}` : "none")));
    }
    this.body.replaceChildren(
      h("div.stats-path", { class: tint }, path),
      ...lines,
      ...graphs,
      ...audio,
    );
  }

  graph(label, value, data, color) {
    const cv = h("canvas.spark", { width: 280, height: 36 });
    const ctx = cv.getContext("2d");
    const n = data.length;
    const shown = Math.min(this.count, n);
    ctx.fillStyle = "rgba(255,255,255,0.06)";
    ctx.fillRect(0, 0, 280, 36);
    if (shown >= 2) {
      let peak = 0;
      for (let k = 0; k < shown; k++) peak = Math.max(peak, data[(this.count - shown + k) % n]);
      if (peak <= 0) peak = 1;
      const dx = 280 / (n - 1);
      ctx.beginPath();
      for (let k = 0; k < shown; k++) {
        const v = data[(this.count - shown + k) % n];
        const x = 280 - (shown - 1 - k) * dx;
        const y = 36 - (v / peak) * 33;
        if (k === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.5;
      ctx.stroke();
      ctx.lineTo(280, 36);
      ctx.lineTo(280 - (shown - 1) * dx, 36);
      ctx.closePath();
      ctx.fillStyle = color + "2e";
      ctx.fill();
    }
    return h("div.graph", h("div.graph-head", h("span", label), h("span", { style: { color } }, value)), cv);
  }
}

// ---- opening ----------------------------------------------------------------------------------------------

let current = null;

/** Open the player for a camera (replacing any open one). */
export function openPlayer(sn, opts, hooks) {
  current?.close();
  const root = document.getElementById("player-root");
  current = new Player(root, sn, opts, hooks);
  window.eufyxPlayer = current; // for poking at it from the console
  return current;
}

export function closePlayer() {
  current?.close();
  current = null;
}

export const playerOpen = () => !!current && !current.closed;
