// eufyX web — the player's timeline (a port of the Android app's Timeline.kt).
//
// One day of a camera's recordings on a canvas. The playhead stays fixed in the middle and the day moves under it:
// drag (with fling) to move through time, wheel or pinch to zoom (1 min .. 3 days) around the playhead, click a moment to
// jump to it. Nothing is asked for while the timeline is moving: one seek goes out when it comes to rest (or when a
// drag holds still for a moment), so the HomeBase isn't asked to restart its feed on every movement. While playing,
// the timeline follows the picture.
//
// Today its right end is now, the live edge: coming to rest there (or in the stretch just before it that the
// HomeBase hasn't saved yet, drawn striped) goes live, and while live the playhead rides the edge. The days either
// side are drawn too (a divider and the day's name at midnight), so the timeline scrolls on into them; coming to rest
// there is a second below 0 (or past a day), which the owner turns into a change of day.
//
// Times are seconds since the shown day's midnight.

import { DAY, clock12 } from "./util.js";

export { DAY };
export const LIVE_RED = "#FF3B30";
const MIN_SPAN = 60;
/** Zoomed right out: three days (the day before, this one, and the next on a past day: what's loaded). */
const MAX_SPAN = 3 * 86400;
/** The zoom levels the - / + buttons step through (seconds across the timeline), and the ones the picker lists. */
export const ZOOM_LEVELS = [60, 300, 900, 1800, 3600, 3 * 3600, 6 * 3600, 12 * 3600, 86400, 3 * 86400];
export const ZOOM_PICKS = [900, 3600, 3 * 3600, 6 * 3600, 12 * 3600, 86400, 3 * 86400];
/** "15m", "3h", "1d"; in between levels (after a pinch) "2.5h". */
export function spanLabel(span) {
  const fmt = (v, u) => `${v >= 10 || Math.abs(v - Math.round(v)) < 0.05 ? Math.round(v) : v.toFixed(1)}${u}`;
  if (span < 3600 * 0.98) return fmt(span / 60, "m");
  if (span < 86400 * 0.98) return fmt(span / 3600, "h");
  return fmt(span / 86400, "d");
}
/** The next level in (dir < 0) or out (dir > 0) from `span`. */
export function zoomStep(span, dir) {
  if (dir > 0) return ZOOM_LEVELS.find((l) => l > span * 1.04) ?? MAX_SPAN;
  return [...ZOOM_LEVELS].reverse().find((l) => l < span / 1.04) ?? MIN_SPAN;
}
export const canZoom = (span, dir) => (dir > 0 ? span < MAX_SPAN * 0.99 : span > MIN_SPAN * 1.01);
const STILL_MS = 280;
const SENT_LIVE = -1e9;
const H = 64; // CSS px
const BAND_TOP = 20;
const BAND_H = H - BAND_TOP - 4;
const SNAP_PX = 14;
const DECAY_K = 2.2 * 4.2; // Compose's exponential decay with frictionMultiplier 2.2

const C = {
  panel2: "#20242D",
  accent: "#4F8CFF",
  muted: "#8A92A3",
  text: "#E7E9EE",
  warn: "#D9A33A",
  person: "#4F8CFF",
  vehicle: "#A78BFA",
  pet: "#34D399",
  motion: "#8A92A3",
};
const TYPE_LABEL = { person: "Person", vehicle: "Vehicle", pet: "Pet", motion: "Motion" };
const rgba = (hex, a) => {
  const n = parseInt(hex.slice(1), 16);
  return `rgba(${n >> 16},${(n >> 8) & 255},${n & 255},${a})`;
};

export class Timeline {
  /**
   * handlers: onSeek(sec) — the timeline came to rest at `sec` (may be < 0 or ≥ a day: the next/previous day);
   * onLive(band) — it came to rest at the live edge (band: in the stretch not saved yet); onSpan(span).
   */
  constructor(canvas, handlers = {}) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.h = handlers;
    this.s = { ranges: [], events: [], prev: null, next: null, nowSec: null, playhead: null, live: false, pendingFrom: null, liveOffered: false, hasNext: false, dayKey: 0, prevLabel: "", nextLabel: "", scrubbable: true, snap: false, highlight: null };
    this.center = DAY / 2;
    this.span = handlers.span ?? 3 * 3600;
    this.touching = false;
    this.target = null;
    this.targetAt = 0;
    this.sentSec = null;
    this.anim = null;
    this.gesture = 0;
    this.width = 0;
    this.hoverX = null;
    this.pointers = new Map();
    this.dataVersion = 0;
    this.allRanges = [];
    this.allEvents = [];
    this.lastSig = "";
    this.initialized = false;
    this.font = getComputedStyle(document.body).fontFamily || "system-ui, sans-serif";
    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(canvas);
    this.bind();
    this.resize();
    const loop = (t) => {
      this.raf = requestAnimationFrame(loop);
      this.frame(t);
    };
    this.raf = requestAnimationFrame(loop);
  }

  destroy() {
    cancelAnimationFrame(this.raf);
    this.ro.disconnect();
    clearTimeout(this.stillTimer);
    clearTimeout(this.wheelTimer);
    cancelAnimationFrame(this.spanAnim);
  }

  /** The owner's state, each frame (cheap: only references are compared). */
  update(next) {
    const s = this.s;
    if (next.ranges !== s.ranges || next.events !== s.events || next.prev !== s.prev || next.next !== s.next) {
      const prev = next.prev;
      const nx = next.next;
      this.allRanges = [...(prev?.ranges ?? []).map(([a, b]) => [a - DAY, b - DAY]), ...next.ranges, ...(nx?.ranges ?? []).map(([a, b]) => [a + DAY, b + DAY])];
      this.allEvents = [
        ...(prev?.events ?? []).map((e) => ({ ...e, startSec: e.startSec - DAY, endSec: e.endSec - DAY })),
        ...next.events,
        ...(nx?.events ?? []).map((e) => ({ ...e, startSec: e.startSec + DAY, endSec: e.endSec + DAY })),
      ];
      this.dataVersion++;
    }
    // Scrolled into the next or previous day and it became the day shown: the same moment, in its seconds.
    if (this.initialized && next.dayKey !== s.dayKey && s.dayKey) {
      const d = Math.round((s.dayKey - next.dayKey) / DAY) * DAY;
      const gliding = !!this.anim;
      if (gliding && this.anim.to != null) {
        this.center = this.anim.to + d;
        this.anim = null;
        this.touching = false;
      } else this.center += d;
      if (this.target != null) this.target += d;
      if (this.target == null && !this.touching) this.center = Math.min(Math.max(this.center, 0), Math.max(1, this.maxSec(next)));
    }
    if (!this.initialized && (next.playhead != null || next.nowSec != null)) {
      this.center = next.playhead ?? next.nowSec;
      this.initialized = true;
    }
    this.s = next;
  }

  setSpan(span) {
    cancelAnimationFrame(this.spanAnim);
    this.spanAnim = 0;
    this.span = Math.min(MAX_SPAN, Math.max(MIN_SPAN, span));
  }

  /** Zoom to `span` with a short glide (on a log scale, so every level takes the same time); tells onSpan. */
  zoomTo(span) {
    const to = Math.min(MAX_SPAN, Math.max(MIN_SPAN, span));
    const from = this.span;
    cancelAnimationFrame(this.spanAnim);
    const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
    const t0 = performance.now();
    const step = (t) => {
      const k = reduce ? 1 : Math.min(1, (t - t0) / 260);
      const e = 1 - Math.pow(1 - k, 3);
      this.span = Math.exp(Math.log(from) + (Math.log(to) - Math.log(from)) * e);
      this.h.onSpan?.(this.span);
      this.spanAnim = k < 1 ? requestAnimationFrame(step) : 0;
    };
    this.spanAnim = requestAnimationFrame(step);
  }

  maxSec(s = this.s) {
    if (s.nowSec != null) return Math.min(Math.max(s.nowSec, 0), DAY);
    return s.hasNext ? 2 * DAY : DAY;
  }

  clamp(v) {
    return Math.min(Math.max(v, -DAY), this.maxSec());
  }

  secAt(x) {
    return this.center + ((x - this.width / 2) / this.width) * this.span;
  }

  // ---- asking for a place -------------------------------------------------------------------------------

  /** Ask for `sec` (once per distinct second) and hold the timeline there until the picture arrives. Returns the second asked for, or null when it went live. */
  send(sec) {
    const s = this.s;
    const n = s.nowSec;
    if (n != null && s.liveOffered) {
      // Within a finger's width of the live edge, or in the stretch not saved yet: live.
      const edge = n - (SNAP_PX / this.width) * this.span;
      if (sec >= Math.min(edge, s.pendingFrom ?? n)) {
        this.target = null;
        if (this.sentSec === SENT_LIVE) return null;
        this.sentSec = SENT_LIVE;
        this.h.onLive?.(sec < edge);
        return null;
      }
    }
    let t = Math.min(Math.max(Math.floor(sec), -DAY), 2 * DAY - 1);
    if (s.snap) {
      // Clips: the event under it (within a finger's width), else the next one after it.
      const tol = (SNAP_PX / this.width) * this.span;
      const e = this.allEvents.find((x) => t >= x.startSec - tol && t <= x.endSec + tol) ?? this.allEvents.find((x) => x.startSec > t);
      if (e) t = e.startSec;
    }
    this.target = t;
    this.targetAt = performance.now();
    if (this.sentSec != null && this.sentSec !== SENT_LIVE && Math.abs(this.sentSec - t) <= 1) return t;
    this.sentSec = t;
    this.h.onSeek?.(t);
    return t;
  }

  settle() {
    const g = this.gesture;
    const t = this.send(this.center);
    if (this.s.snap && t != null && Math.abs(t - this.center) > 0.5) this.glideTo(t, 280, g);
    else this.touching = false;
  }

  glideTo(to, ms, gesture = this.gesture, linear = false) {
    this.anim = { kind: "tween", from: this.center, to, t0: performance.now(), ms, gesture, linear };
  }

  // ---- input --------------------------------------------------------------------------------------------

  bind() {
    const cv = this.canvas;
    const local = (e) => e.clientX - cv.getBoundingClientRect().left;

    cv.addEventListener("pointerdown", (e) => {
      if (e.button > 0) return;
      cv.setPointerCapture(e.pointerId);
      const x = local(e);
      this.pointers.set(e.pointerId, x);
      if (this.pointers.size === 2) {
        // A pinch: undo whatever the first finger dragged before the second landed, and cancel its seek.
        const was = this.drag;
        clearTimeout(this.stillTimer);
        if (was?.mode === "pan") this.center = was.c0;
        const [x1, x2] = [...this.pointers.values()];
        this.drag = { mode: "pinch", dist: Math.abs(x2 - x1) || 1, span: this.span };
        return;
      }
      if (!this.s.scrubbable) {
        this.drag = { mode: "tap", x0: x, travel: 0 };
        return;
      }
      this.anim = null;
      this.gesture++;
      this.touching = true;
      this.sentSec = null;
      this.drag = { mode: "pan", x0: x, lastX: x, c0: this.center, moved: false, samples: [{ t: performance.now(), x }], slop: e.pointerType === "mouse" ? 3 : 8 };
    });

    cv.addEventListener("pointermove", (e) => {
      const x = local(e);
      if (e.pointerType === "mouse") this.hoverX = x;
      if (this.pointers.has(e.pointerId)) this.pointers.set(e.pointerId, x);
      const d = this.drag;
      if (!d) return;
      if (d.mode === "pinch") {
        if (this.pointers.size === 2) {
          const [x1, x2] = [...this.pointers.values()];
          this.setSpan((d.span * d.dist) / (Math.abs(x2 - x1) || 1));
          this.h.onSpan?.(this.span);
        }
        return;
      }
      if (d.mode === "tap") {
        d.travel = Math.max(d.travel, Math.abs(x - d.x0));
        return;
      }
      const dx = x - d.lastX;
      d.lastX = x;
      if (!d.moved && Math.abs(x - d.x0) > d.slop) d.moved = true;
      if (!d.moved) return;
      cv.style.cursor = "grabbing";
      this.center = this.clamp(this.center - (dx / this.width) * this.span);
      const now = performance.now();
      d.samples.push({ t: now, x });
      while (d.samples.length > 2 && now - d.samples[0].t > 100) d.samples.shift();
      // A drag resting on a spot for a moment: start that seek now, before the button comes up.
      clearTimeout(this.stillTimer);
      this.stillTimer = setTimeout(() => {
        if (this.drag === d) this.send(this.center);
      }, STILL_MS);
    });

    const end = (e) => {
      const had = this.pointers.has(e.pointerId);
      this.pointers.delete(e.pointerId);
      clearTimeout(this.stillTimer);
      const d = this.drag;
      if (!d || !had) return;
      if (d.mode === "pinch") {
        if (this.pointers.size === 0) {
          this.drag = null;
          this.touching = false;
        }
        return;
      }
      this.drag = null;
      cv.style.cursor = "";
      const x = local(e);
      if (d.mode === "tap") {
        // Clips only, nothing to scrub through: a click on an event plays it.
        if (e.type !== "pointerup" || d.travel > 8) return;
        const sec = this.secAt(x);
        const tol = (SNAP_PX / this.width) * this.span;
        const hit = this.allEvents
          .filter((ev) => sec >= ev.startSec - tol && sec <= ev.endSec + tol)
          .sort((a, b) => Math.abs((a.startSec + a.endSec) / 2 - sec) - Math.abs((b.startSec + b.endSec) / 2 - sec))[0];
        if (hit) this.h.onSeek?.(hit.startSec);
        return;
      }
      const g = this.gesture;
      if (d.moved) {
        const s0 = d.samples[0];
        const s1 = d.samples.at(-1);
        const recent = performance.now() - s1.t < 80;
        // A fling needs a few samples over a real stretch of time (a jump between two events isn't a speed).
        const vpx = recent && d.samples.length >= 3 && s1.t - s0.t >= 30 ? (s1.x - s0.x) / (s1.t - s0.t) : 0; // px per ms
        const v = ((-vpx * 1000) / this.width) * this.span; // seconds of timeline per second
        if (Math.abs(v) > this.span * 0.15) {
          // It glides at most about a screenful further.
          const glide = Math.max(-this.span, Math.min(this.span, v / DECAY_K));
          const to = this.clamp(this.center + glide);
          const t = this.send(to);
          if (this.s.snap) this.glideTo(t ?? to, 320, g);
          else this.anim = { kind: "decay", from: this.center, to, t0: performance.now(), gesture: g };
        } else this.settle();
      } else if (e.type === "pointerup") {
        // Click: play that moment and glide it to the playhead (the seek goes out now; the glide is for the eye).
        const to = this.clamp(this.secAt(x));
        const t = this.send(to);
        this.glideTo(this.s.snap && t != null ? t : to, 220, g);
      } else this.touching = false;
    };
    cv.addEventListener("pointerup", end);
    cv.addEventListener("pointercancel", end);
    cv.addEventListener("pointerleave", () => {
      this.hoverX = null;
    });

    // The wheel (and a touchpad's scroll or pinch) zooms in and out around the playhead, which stays in the middle:
    // it never moves through time, so it never seeks. Dragging does that.
    cv.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const px = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? this.width : 1;
        const d = (Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX) * px;
        // A pinch (ctrl-wheel) sends small steps; a mouse wheel ~100 a notch (about 1.3x per notch).
        const k = e.ctrlKey || e.metaKey ? 0.01 : 0.0025;
        this.setSpan(this.span * Math.exp(d * k));
        this.h.onSpan?.(this.span);
      },
      { passive: false },
    );
  }

  // ---- per frame ----------------------------------------------------------------------------------------

  frame(t) {
    const dt = Math.min(50, t - (this.lastFrame || t));
    this.lastFrame = t;
    const s = this.s;
    const a = this.anim;
    if (a) {
      if (a.kind === "tween") {
        const k = Math.min(1, (performance.now() - a.t0) / a.ms);
        const e = a.linear ? k : 1 - Math.pow(1 - k, 3);
        this.center = a.from + (a.to - a.from) * e;
        if (k >= 1) this.endAnim(a);
      } else {
        const secs = (performance.now() - a.t0) / 1000;
        const f = 1 - Math.exp(-DECAY_K * secs);
        const v = a.from + (a.to - a.from) * f;
        const c = this.clamp(v);
        this.center = c;
        if (f > 0.996 || c !== v) this.endAnim(a);
      }
    } else if (!this.touching && s.playhead != null) {
      const p = s.playhead;
      if (s.live) {
        // Ride the live edge; coming back to it from the past, glide there.
        this.target = null;
        const d = p - this.center;
        if (Math.abs(d) <= 10 || Math.abs(d) >= this.span) this.center = p;
        else this.center += d * (1 - Math.pow(0.8, dt / 16));
      } else {
        if (this.target != null && Math.abs(p - this.target) > 6 && performance.now() - this.targetAt < 10_000) {
          // A seek is on its way: hold the timeline where it was asked for.
        } else {
          this.target = null;
          this.center = p;
        }
      }
    }
    const sig = `${this.center.toFixed(3)}|${this.span.toFixed(1)}|${s.nowSec == null ? "" : s.nowSec.toFixed(2)}|${this.hoverX}|${this.touching}|${s.live}|${s.pendingFrom}|${s.highlight}|${s.liveOffered}|${s.scrubbable}|${this.dataVersion}|${this.width}`;
    if (sig === this.lastSig) return;
    this.lastSig = sig;
    this.draw();
  }

  endAnim(a) {
    this.anim = null;
    if (a.gesture === this.gesture) this.touching = false;
  }

  resize() {
    const r = this.canvas.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    this.width = r.width;
    this.canvas.width = Math.max(1, Math.round(r.width * dpr));
    this.canvas.height = Math.round(H * dpr);
    this.dpr = dpr;
    this.lastSig = "";
  }

  // ---- drawing ------------------------------------------------------------------------------------------

  draw() {
    const { ctx, width: w } = this;
    if (!w) return;
    const s = this.s;
    ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
    ctx.clearRect(0, 0, w, H);
    const span = this.span;
    const a = this.center - span / 2;
    const x = (sec) => ((sec - a) / span) * w;
    const bandTop = BAND_TOP;
    const bandH = BAND_H;
    const endSec = s.nowSec == null && s.hasNext ? 2 * DAY : DAY;
    const nowF = s.nowSec;
    const font = (size, weight = 500) => `${weight} ${size}px ${this.font}`;

    // band background: the days drawn (the one before, this one, and on a past day the one after)
    const dx0 = Math.max(0, x(-DAY));
    const dx1 = Math.min(w, x(endSec));
    if (dx1 > dx0) {
      ctx.fillStyle = C.panel2;
      ctx.beginPath();
      ctx.roundRect(dx0, bandTop, dx1 - dx0, bandH, 8);
      ctx.fill();
    }
    ctx.save();
    ctx.beginPath();
    ctx.roundRect(dx0, bandTop, Math.max(0, dx1 - dx0), bandH, 8);
    ctx.clip();

    // 24/7 coverage
    for (const [r0, r1] of this.allRanges) {
      const x0 = Math.max(0, x(r0));
      const x1 = Math.min(w, x(r1));
      if (x1 <= x0) continue;
      ctx.fillStyle = rgba(C.accent, 0.22);
      ctx.fillRect(x0, bandTop, x1 - x0, bandH);
      ctx.fillStyle = rgba(C.accent, 0.85);
      ctx.fillRect(x0, bandTop + bandH - 2, x1 - x0, 2);
    }

    // later today: faint hatching
    if (nowF != null && nowF < DAY) {
      const xn = Math.max(0, x(nowF));
      const xe = Math.min(w, x(DAY));
      if (xn < xe) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(xn, bandTop, xe - xn, bandH);
        ctx.clip();
        ctx.strokeStyle = "rgba(255,255,255,0.13)";
        ctx.lineWidth = 1;
        ctx.beginPath();
        for (let gx = xn - bandH; gx < xe; gx += 7) {
          ctx.moveTo(gx, bandTop + bandH);
          ctx.lineTo(gx + bandH, bandTop);
        }
        ctx.stroke();
        ctx.restore();
      }
    }

    // Not saved yet (today, from the end of the 24/7 footage to now): accent stripes, labelled where there's room.
    if (nowF != null && s.pendingFrom != null && s.pendingFrom < nowF) {
      const xn = x(nowF);
      const xp = Math.min(x(s.pendingFrom), xn - 8);
      const x0 = Math.max(0, xp);
      const x1 = Math.min(w, xn);
      if (x1 > x0) {
        ctx.save();
        ctx.fillStyle = rgba(C.accent, 0.1);
        ctx.fillRect(x0, bandTop, x1 - x0, bandH);
        ctx.beginPath();
        ctx.rect(x0, bandTop, x1 - x0, bandH);
        ctx.clip();
        ctx.strokeStyle = rgba(C.accent, 0.42);
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        for (let gx = xp - bandH; gx < x1; gx += 6) {
          ctx.moveTo(gx, bandTop + bandH);
          ctx.lineTo(gx + bandH, bandTop);
        }
        ctx.stroke();
        ctx.font = font(10.5);
        const gap = nowF - s.pendingFrom;
        const pad = 8;
        const label = [pendingMessage(gap), "Still being saved"].find((t) => ctx.measureText(t).width + pad * 2 <= xn - xp);
        if (label) {
          const tw = ctx.measureText(label).width;
          const lx = Math.min(Math.max((xp + xn) / 2 - tw / 2, x0 + pad / 2), Math.max(x0 + pad / 2, x1 - tw - pad / 2));
          const ly = bandTop + bandH / 2;
          ctx.fillStyle = "rgba(16,19,24,0.7)";
          ctx.beginPath();
          ctx.roundRect(lx - 4, ly - 8, tw + 8, 16, 4);
          ctx.fill();
          ctx.fillStyle = "rgba(255,255,255,0.9)";
          ctx.textBaseline = "middle";
          ctx.textAlign = "left";
          ctx.fillText(label, lx, ly + 0.5);
        }
        ctx.restore();
      }
    }

    // events
    const hoverEv = this.hoverX != null && !this.touching ? this.eventAt(this.hoverX) : null;
    for (const e of this.allEvents) {
      const x0 = x(e.startSec);
      const x1 = Math.max(x0 + 3, x(e.endSec));
      if (x1 < 0 || x0 > w) continue;
      const type = e.types?.[0] ?? "motion";
      ctx.fillStyle = C[type] ?? C.motion;
      if (e === hoverEv) ctx.fillStyle = lighten(C[type] ?? C.motion);
      ctx.beginPath();
      ctx.roundRect(x0, bandTop + bandH * 0.22, x1 - x0, bandH * 0.56, 2);
      ctx.fill();
      if (s.highlight && e.id === s.highlight && Math.abs(e.startSec) < DAY * 1.01) {
        ctx.strokeStyle = "#fff";
        ctx.lineWidth = 1.5;
        ctx.stroke();
      }
    }
    ctx.restore();

    // Ticks: labelled majors at least ~76 px apart, unlabelled minors down to ~9 px apart. 12-hour labels.
    const steps = [1, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200, 86400];
    const pps = w / span;
    const major = steps.find((st) => st * pps >= 76) ?? 86400;
    const minor = steps.find((st) => st * pps >= 9 && major % st === 0 && st < major);
    const lo = Math.max(-DAY, a);
    const hi = Math.min(endSec, a + span);
    ctx.lineWidth = 1;
    if (minor) {
      for (let m = Math.floor(lo / minor) * minor; m <= hi; m += minor) {
        if (mod(m, major) === 0) continue;
        const mx = Math.round(x(m)) + 0.5;
        const half = mod(m, minor * 5) === 0 && minor * 5 < major;
        ctx.strokeStyle = half ? "rgba(255,255,255,0.25)" : "rgba(255,255,255,0.14)";
        ctx.beginPath();
        ctx.moveTo(mx, bandTop - (half ? 3 : 2));
        ctx.lineTo(mx, bandTop + bandH * (half ? 0.28 : 0.16));
        ctx.stroke();
      }
    }
    ctx.font = font(10.5);
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    const hovX = this.hoverX != null && !this.touching ? this.hoverX : null;
    for (let t = Math.floor(lo / major) * major; t <= hi; t += major) {
      const tx = Math.round(x(t)) + 0.5;
      if (tx < 0) continue;
      ctx.strokeStyle = "rgba(255,255,255,0.33)";
      ctx.beginPath();
      ctx.moveTo(tx, bandTop - 5);
      ctx.lineTo(tx, bandTop + bandH * 0.4);
      ctx.stroke();
      if (hovX != null && Math.abs(tx - hovX) < 46) continue;
      if (this.touching && Math.abs(tx - w / 2) < 50) continue;
      const tt = mod(t, DAY);
      const label = major < 60 ? clock12(tt, { seconds: true }) : major < 3600 ? clock12(tt) : clock12(tt).replace(":00 ", " ");
      ctx.fillStyle = C.muted;
      ctx.fillText(label, tx, 3);
    }

    // Midnight between days: a divider, and the day's name either side.
    ctx.font = font(10.5, 600);
    ctx.textBaseline = "bottom";
    for (const [mid, before, after] of [[0, s.prevLabel, ""], [DAY, "", s.hasNext ? s.nextLabel : ""]]) {
      const mx = x(mid);
      if (mx < -80 || mx > w + 80 || (mid === DAY && endSec === DAY)) continue;
      ctx.strokeStyle = "rgba(255,255,255,0.6)";
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(mx, bandTop - 2);
      ctx.lineTo(mx, bandTop + bandH);
      ctx.stroke();
      ctx.fillStyle = "rgba(255,255,255,0.9)";
      if (before) {
        ctx.textAlign = "right";
        ctx.fillText(before, mx - 5, bandTop + bandH - 3);
      }
      if (after) {
        ctx.textAlign = "left";
        ctx.fillText(after, mx + 5, bandTop + bandH - 3);
      }
    }

    // the live edge (now): a red line with a dot on top
    if (nowF != null && s.liveOffered) {
      const xn = x(nowF);
      if (xn > -4 && xn < w + 4) {
        ctx.strokeStyle = "rgba(255,59,48,0.9)";
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.moveTo(xn, bandTop);
        ctx.lineTo(xn, bandTop + bandH);
        ctx.stroke();
        ctx.fillStyle = LIVE_RED;
        ctx.beginPath();
        ctx.arc(xn, bandTop - 1, 3.5, 0, Math.PI * 2);
        ctx.fill();
      }
    }

    // hover line + readout (mouse)
    const px = w / 2;
    if (hovX != null && Math.abs(hovX - px) > 3) {
      const sec = this.secAt(hovX);
      ctx.fillStyle = "rgba(255,255,255,0.4)";
      ctx.fillRect(Math.round(hovX), bandTop - 4, 1, bandH + 4);
      let label;
      if (hoverEv) label = `${(hoverEv.types?.length ? hoverEv.types : ["motion"]).map((t) => TYPE_LABEL[t] ?? t).join(" + ")} · ${clock12(mod(hoverEv.startSec, DAY))} · ${Math.max(1, hoverEv.endSec - hoverEv.startSec)}s`;
      else if (nowF != null && sec > nowF) label = "Later";
      else label = clock12(mod(Math.floor(sec), DAY), { seconds: span <= 3 * 3600 });
      pill(ctx, this.font, label, hovX, w, "rgba(40,44,54,0.96)", C.text);
    }

    // the fixed playhead (red while live: it rides the live edge)
    ctx.fillStyle = "rgba(0,0,0,0.5)";
    ctx.fillRect(Math.round(px) - 2, bandTop - 6, 4, H - bandTop + 6);
    ctx.fillStyle = s.live ? LIVE_RED : "#fff";
    ctx.fillRect(Math.round(px) - 1, bandTop - 6, 2, H - bandTop + 6);

    // while moving it: what's under the playhead (the time, LIVE at the live edge, or that it's not saved yet)
    if (this.touching) {
      const edge = nowF != null && s.liveOffered ? nowF - (SNAP_PX / w) * span : null;
      const atLive = edge != null && this.center >= edge;
      const inPending = !atLive && nowF != null && s.pendingFrom != null && this.center >= s.pendingFrom;
      const label = atLive ? "LIVE" : inPending ? "Still being saved" : clock12(mod(Math.floor(this.center), DAY), { seconds: span <= 1800 });
      pill(ctx, this.font, label, px, w, atLive ? LIVE_RED : "#fff", atLive ? "#fff" : "#111", atLive ? 700 : 600);
    }
  }

  eventAt(px) {
    const sec = this.secAt(px);
    const tol = (5 / this.width) * this.span;
    let best = null;
    let bestD = Infinity;
    for (const e of this.allEvents) {
      const d = sec < e.startSec ? e.startSec - sec : sec > e.endSec ? sec - e.endSec : 0;
      if (d < bestD) [best, bestD] = [e, d];
    }
    return bestD <= tol ? best : null;
  }
}

/** The stretch the HomeBase hasn't saved yet (`gap` seconds of it): what to say about it. */
export function pendingMessage(gap) {
  return `Still being saved · ready in ${gap <= 120 ? "about a minute" : "a few minutes"}`;
}

const mod = (a, n) => ((a % n) + n) % n;

function pill(ctx, fontFamily, text, cx, maxW, bg, fg, weight = 600) {
  ctx.font = `${weight} 11px ${fontFamily}`;
  const tw = ctx.measureText(text).width;
  const pw = tw + 14;
  const x = Math.min(Math.max(cx - pw / 2, 0), maxW - pw);
  ctx.fillStyle = bg;
  ctx.beginPath();
  ctx.roundRect(x, 0, pw, 17, 8.5);
  ctx.fill();
  ctx.fillStyle = fg;
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.fillText(text, x + pw / 2, 9);
}

function lighten(hex) {
  const n = parseInt(hex.slice(1), 16);
  const ch = (v) => Math.min(255, Math.round(v + (255 - v) * 0.3));
  return `rgb(${ch(n >> 16)},${ch((n >> 8) & 255)},${ch(n & 255)})`;
}
