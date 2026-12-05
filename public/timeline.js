// A day timeline on a canvas: 24/7 coverage, event marks, smooth zoom and pan. The white playhead stays fixed
// in the middle and the day moves under it: drag (with fling) or swipe a trackpad to move through time, wheel
// or pinch to zoom around the playhead, click a moment to jump there.
//
// Times are seconds into the day (0 … 86400). The owner feeds data and the playhead position in and gets
// callbacks out: onSeek(sec, event) for a click, onScrubEnd(sec) once a drag or fling comes to rest (or the
// pointer rests on a spot mid-drag). Nothing is sent while the timeline is moving.

export const DAY = 86400;
const MIN_SPAN = 60; // most zoomed in: one minute across
const H = 76; // CSS px
const TRACK_Y = 30;
const TRACK_H = 40;

/** 12-hour clock for a second of the day: "3 PM", "3:30 PM", "3:30:15 PM". */
export function clock12(sec, { seconds = false, minutes = true } = {}) {
  sec = Math.floor(((sec % DAY) + DAY) % DAY);
  const h24 = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  const h = h24 % 12 || 12;
  const ap = h24 < 12 ? "AM" : "PM";
  if (seconds) return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")} ${ap}`;
  if (!minutes) return `${h} ${ap}`;
  return `${h}:${String(m).padStart(2, "0")} ${ap}`;
}

// Event types: colour (CSS --ev-*) and a 24×24 line glyph drawn inside the mark when it's wide enough.
const TYPE_LABEL = { person: "Person", vehicle: "Vehicle", pet: "Pet", motion: "Motion" };
const GLYPHS = {
  person: "M15.2 7a3.2 3.2 0 1 1-6.4 0a3.2 3.2 0 1 1 6.4 0M5.5 20a6.5 6.5 0 0 1 13 0",
  vehicle: "M5 16.8H3.5v-3.4c0-.8.5-1.5 1.3-1.7l2-.6 2.4-3.4c.4-.5 1-.8 1.6-.8h4.6c.6 0 1.2.3 1.6.8l2.7 3.4 1.5.4c.8.2 1.3.9 1.3 1.7v3.6H19M9 16.8h6M9 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M19 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M8.4 11.2h10.4M13.2 7.3v3.9",
  pet: "M5 9.5L6 3.8l4.2 3.1a8 8 0 0 1 3.6 0L18 3.8l1 5.7c.7 1.1 1 2.4 1 3.7 0 4.2-3.6 6.8-8 6.8s-8-2.6-8-6.8c0-1.3.3-2.6 1-3.7zM9.2 13.2h.01M14.8 13.2h.01",
  motion: "M4.5 19.5c-.5-7.6 4.2-13.4 13-14.5.6 8.6-4.8 14-13 14.5zM4.5 19.5l8-8M16 17h4M18 20.5h2.5",
};
const glyphPaths = {};

const LABEL_STEPS = [60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600];
const MINOR_FOR = { 60: 10, 120: 30, 300: 60, 600: 120, 900: 300, 1800: 300, 3600: 900, 7200: 1800, 10800: 3600, 21600: 3600 };

export class Timeline {
  constructor(canvas, handlers = {}) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.h = handlers;
    // The playhead is fixed in the middle; the view is `span` seconds around `center`, and the day moves.
    this.center = DAY / 2;
    this.vs = DAY;
    this.targetCenter = this.center;
    this.targetSpan = this.vs;
    this.ranges = [];
    this.events = [];
    this.playhead = null;
    this.highlight = null; // event id to highlight (the one playing)
    this.now = null; // seconds into the day that "now" is, when the day is today
    this.loading = false;
    this.hoverX = null;
    this.drag = null; // {mode: "pan"|"pinch", …}
    this.velocity = 0; // sec per ms, for pan inertia
    this.settling = false; // a fling is gliding to a stop; it seeks when it rests
    this.pending = null; // {sec, at}: a seek was sent, hold the view there until the picture arrives
    this.stillTimer = 0;
    this.wheelTimer = 0;
    this.pointers = new Map();
    this.width = 0;
    this.raf = 0;
    this.lastFrame = 0;

    const css = getComputedStyle(document.documentElement);
    const v = (name, fb) => css.getPropertyValue(name).trim() || fb;
    this.c = {
      accent: v("--accent", "#4f8cff"),
      warn: v("--warn", "#d9a33a"),
      text: v("--text", "#e7e9ee"),
      muted: v("--muted", "#8a92a3"),
      bg: v("--panel", "#181b22"),
      person: v("--ev-person", "#4f8cff"),
      vehicle: v("--ev-vehicle", "#a78bfa"),
      pet: v("--ev-pet", "#34d399"),
      motion: v("--ev-motion", "#8a92a3"),
    };
    this.font = getComputedStyle(document.body).fontFamily;

    new ResizeObserver(() => this.resize()).observe(canvas);
    this.bind();
    this.resize();
  }

  // ---- data in ----------------------------------------------------------------------------

  setData({ ranges, events, now, loading }) {
    if (ranges) this.ranges = ranges;
    if (events) this.events = events;
    if (now !== undefined) this.now = now;
    if (loading !== undefined) this.loading = loading;
    this.redraw();
  }

  /** The picture's position. The timeline follows it unless the viewer is moving it or a seek hasn't landed. */
  setPlayhead(sec, highlight = null) {
    if (sec === this.playhead && highlight === this.highlight) return;
    this.playhead = sec;
    this.highlight = highlight;
    if (sec !== null && this.pending) {
      if (Math.abs(sec - this.pending.sec) <= 6 || performance.now() - this.pending.at > 10_000) this.pending = null;
    }
    if (sec !== null && !this.busy()) {
      const far = Math.abs(sec - this.targetCenter) > this.targetSpan * 0.25;
      this.targetCenter = sec;
      if (far) this.center = sec; // a jump: snap rather than sweep across the day
    }
    this.redraw();
  }

  /** The owner is now playing `sec` (maybe not where the timeline stopped: a gap jumps to the next recording). */
  hold(sec) {
    if (this.drag) return;
    this.pending = { sec, at: performance.now() };
    this.settling = false;
    this.velocity = 0;
    this.targetCenter = this.clampCenter(sec);
    this.redraw();
  }

  busy() {
    return !!this.drag || this.settling || !!this.pending || Math.abs(this.velocity) > 1e-4;
  }

  /** Show `span` seconds starting at `a` (kept for callers that think in windows): centres on its middle. */
  setView(a, span, animate = true) {
    span = Math.min(DAY, Math.max(MIN_SPAN, span));
    this.targetSpan = span;
    this.targetCenter = this.clampCenter(a + span / 2);
    if (!animate) [this.center, this.vs] = [this.targetCenter, this.targetSpan];
    this.redraw();
  }

  /** Zoom to `span` around the playhead (the middle). */
  zoomTo(span) {
    this.targetSpan = Math.min(DAY, Math.max(MIN_SPAN, span));
    this.redraw();
  }

  span() {
    return this.targetSpan;
  }

  clampCenter(c) {
    return Math.min(Math.max(c, 0), this.now !== null ? Math.min(this.now, DAY - 1) : DAY - 1);
  }

  // ---- geometry ---------------------------------------------------------------------------

  x(sec) {
    return ((sec - (this.center - this.vs / 2)) / this.vs) * this.width;
  }

  sec(x) {
    return this.center - this.vs / 2 + (x / this.width) * this.vs;
  }

  localX(e) {
    return e.clientX - this.canvas.getBoundingClientRect().left;
  }

  eventAt(x) {
    const s = this.sec(x);
    const tol = (5 / this.width) * this.vs;
    let best = null;
    let bestD = Infinity;
    for (const e of this.events) {
      const d = s < e.startSec ? e.startSec - s : s > e.endSec ? s - e.endSec : 0;
      if (d < bestD) [best, bestD] = [e, d];
    }
    return bestD <= tol ? best : null;
  }

  covered(sec) {
    return this.ranges.some(([a, b]) => sec >= a && sec < b);
  }

  /** Ask for the moment under the playhead (once it differs from the last ask) and hold there until it plays. */
  settle() {
    this.settling = false;
    const s = Math.round(Math.min(Math.max(this.center, 0), DAY - 1));
    this.targetCenter = this.center;
    if (this.pending && Math.abs(this.pending.sec - s) <= 1) return;
    this.pending = { sec: s, at: performance.now() };
    this.h.onScrubEnd?.(s);
  }

  // ---- interaction ------------------------------------------------------------------------

  bind() {
    const cv = this.canvas;
    cv.addEventListener("pointerdown", (e) => {
      cv.setPointerCapture(e.pointerId);
      this.pointers.set(e.pointerId, this.localX(e));
      this.velocity = 0;
      this.settling = false;
      this.targetCenter = this.center;
      if (this.pointers.size === 2) {
        const [x1, x2] = [...this.pointers.values()];
        this.drag = { mode: "pinch", dist: Math.abs(x2 - x1) || 1, span: this.vs };
        return;
      }
      const x = this.localX(e);
      this.drag = { mode: "pan", x0: x, c0: this.center, moved: false, lastX: x, lastT: performance.now() };
      this.redraw();
    });

    cv.addEventListener("pointermove", (e) => {
      const x = this.localX(e);
      this.hoverX = x;
      if (this.pointers.has(e.pointerId)) this.pointers.set(e.pointerId, x);
      const d = this.drag;
      if (!d) {
        cv.style.cursor = "grab";
        return this.redraw();
      }
      if (d.mode === "pinch" && this.pointers.size === 2) {
        const [x1, x2] = [...this.pointers.values()];
        const span = Math.min(DAY, Math.max(MIN_SPAN, (d.span * d.dist) / (Math.abs(x2 - x1) || 1)));
        this.vs = this.targetSpan = span;
        this.redraw();
      } else if (d.mode === "pan") {
        if (Math.abs(x - d.x0) > 4) d.moved = true;
        if (!d.moved) return;
        cv.style.cursor = "grabbing";
        this.center = this.targetCenter = this.clampCenter(d.c0 - ((x - d.x0) / this.width) * this.vs);
        const now = performance.now();
        const dt = now - d.lastT;
        if (dt > 0) this.velocity = 0.8 * ((-(x - d.lastX) / this.width) * this.vs) / dt + 0.2 * this.velocity;
        d.lastX = x;
        d.lastT = now;
        // Holding still on a spot for a moment: start that seek before the button comes up.
        clearTimeout(this.stillTimer);
        this.stillTimer = setTimeout(() => { if (this.drag === d) this.settle(); }, 280);
        this.redraw();
      }
    });

    const end = (e) => {
      this.pointers.delete(e.pointerId);
      clearTimeout(this.stillTimer);
      const d = this.drag;
      if (!d) return;
      if (d.mode === "pinch") {
        if (this.pointers.size === 0) this.drag = null;
        return;
      }
      this.drag = null;
      this.canvas.style.cursor = "grab";
      const x = this.localX(e);
      if (d.moved) {
        if (performance.now() - d.lastT > 80) this.velocity = 0; // let go after holding still
        if (Math.abs(this.velocity) > 1e-4) this.settling = true; // the glide seeks when it stops
        else this.settle();
      } else if (e.type === "pointerup") {
        // Click: glide that moment to the playhead and play it now.
        const ev = this.eventAt(x);
        const s = Math.min(Math.max(this.sec(x), 0), DAY - 1);
        this.targetCenter = this.clampCenter(ev ? ev.startSec : s);
        this.pending = { sec: Math.round(this.targetCenter), at: performance.now() };
        this.h.onSeek?.(s, ev);
      }
      this.redraw();
    };
    cv.addEventListener("pointerup", end);
    cv.addEventListener("pointercancel", end);
    cv.addEventListener("pointerleave", () => {
      if (!this.drag) {
        this.hoverX = null;
        this.redraw();
      }
    });

    cv.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const px = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? this.width : 1;
        const dx = e.deltaX * px;
        const dy = e.deltaY * px;
        if (Math.abs(dx) > Math.abs(dy) && !e.ctrlKey) {
          // Trackpad swipe: move through time, and seek once the swiping stops.
          this.velocity = 0;
          this.settling = true;
          this.center = this.targetCenter = this.clampCenter(this.center + (dx / this.width) * this.vs);
          clearTimeout(this.wheelTimer);
          this.wheelTimer = setTimeout(() => { this.wheelTimer = 0; this.settle(); }, 250);
        } else {
          // Zoom around the playhead.
          this.targetSpan = Math.min(DAY, Math.max(MIN_SPAN, this.targetSpan * Math.exp(dy * (e.ctrlKey ? 0.01 : 0.0018))));
        }
        this.redraw();
      },
      { passive: false },
    );
  }

  // ---- drawing ----------------------------------------------------------------------------

  resize() {
    const r = this.canvas.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    this.width = r.width;
    this.canvas.width = Math.round(r.width * dpr);
    this.canvas.height = Math.round(H * dpr);
    this.dpr = dpr;
    this.redraw();
  }

  redraw() {
    if (!this.raf) this.raf = requestAnimationFrame((t) => this.frame(t));
  }

  frame(t) {
    this.raf = 0;
    const dt = Math.min(50, t - (this.lastFrame || t));
    this.lastFrame = t;
    let moving = false;
    // Inertia after a fling; it asks for the resting spot when it stops.
    if (!this.drag && Math.abs(this.velocity) > 1e-4) {
      const c = this.clampCenter(this.center + this.velocity * dt);
      if (c !== this.center + this.velocity * dt) this.velocity = 0; // hit the start of the day or now
      this.center = this.targetCenter = c;
      this.velocity *= Math.pow(0.92, dt / 16);
      if (Math.abs(this.velocity) <= 1e-4) this.velocity = 0;
      moving = true;
    }
    if (this.settling && !this.drag && this.velocity === 0 && !this.wheelTimer) this.settle();
    // Ease towards the targets (zoom steps and follow glide instead of jumping).
    const k = 1 - Math.pow(1 - 0.3, dt / 16);
    const dc = this.targetCenter - this.center;
    if (Math.abs(dc) > this.vs * 1e-4) { this.center += dc * k; moving = true; } else this.center = this.targetCenter;
    const ds = this.targetSpan - this.vs;
    if (Math.abs(ds) > this.vs * 1e-4) { this.vs += ds * k; moving = true; } else this.vs = this.targetSpan;
    this.draw();
    if (moving) this.redraw();
  }

  draw() {
    const { ctx, width: w, c } = this;
    if (!w) return;
    ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
    ctx.clearRect(0, 0, w, H);
    const a = this.center - this.vs / 2;
    const b = this.center + this.vs / 2;
    const span = this.vs;
    const pps = w / span; // px per second
    const d0 = Math.max(0, this.x(0));
    const d1 = Math.min(w, this.x(DAY));

    // Track (the day only; before midnight / after the end of the day stays empty)
    roundRect(ctx, d0, TRACK_Y, Math.max(0, d1 - d0), TRACK_H, 8);
    ctx.fillStyle = "rgb(255 255 255 / 0.035)";
    ctx.fill();
    ctx.save();
    roundRect(ctx, d0, TRACK_Y, Math.max(0, d1 - d0), TRACK_H, 8);
    ctx.clip();

    // 24/7 coverage: a soft tint across the track, with a crisp line along its foot.
    for (const [s, e] of this.ranges) {
      if (e < a || s > b) continue;
      const x1 = Math.max(this.x(s), -2);
      const x2 = Math.min(this.x(e), w + 2);
      ctx.fillStyle = withAlpha(c.accent, 0.13);
      ctx.fillRect(x1, TRACK_Y, Math.max(x2 - x1, 1), TRACK_H);
      ctx.fillStyle = withAlpha(c.accent, 0.55);
      ctx.fillRect(x1, TRACK_Y + TRACK_H - 3, Math.max(x2 - x1, 1), 3);
    }

    // Not yet recorded (later today).
    if (this.now !== null && this.now < b) {
      const x0 = Math.max(0, this.x(this.now));
      ctx.fillStyle = "rgb(0 0 0 / 0.28)";
      ctx.fillRect(x0, TRACK_Y, w - x0, TRACK_H);
      ctx.save();
      ctx.beginPath();
      ctx.rect(x0, TRACK_Y, w - x0, TRACK_H);
      ctx.clip();
      ctx.strokeStyle = "rgb(255 255 255 / 0.05)";
      ctx.lineWidth = 1;
      ctx.beginPath();
      for (let x = x0 - (x0 % 8) - TRACK_H; x < w; x += 8) {
        ctx.moveTo(x, TRACK_Y + TRACK_H);
        ctx.lineTo(x + TRACK_H, TRACK_Y);
      }
      ctx.stroke();
      ctx.restore();
    }

    // Events
    const hoverEv = this.hoverX !== null && !this.drag ? this.eventAt(this.hoverX) : null;
    const ey = TRACK_Y + 7;
    const eh = TRACK_H - 17;
    let lastGlyphX = -Infinity;
    for (const e of this.events) {
      if (e.endSec < a || e.startSec > b) continue;
      const x1 = this.x(e.startSec);
      const wd = Math.max(this.x(e.endSec) - x1, 3);
      const on = e.id === this.highlight;
      const type = e.types?.[0] ?? "motion";
      const base = c[type] ?? c.accent;
      ctx.fillStyle = on ? c.warn : e === hoverEv ? lighten(base) : base;
      roundRect(ctx, x1, ey, wd, eh, Math.min(3, wd / 2));
      ctx.fill();
      if (wd >= 20 && x1 - lastGlyphX >= 22) {
        drawGlyph(ctx, type, x1 + Math.min(wd / 2, 12), ey + eh / 2, 16, on ? "#111" : "#fff");
        lastGlyphX = x1;
      }
    }
    if (this.loading) {
      const sweep = ((performance.now() / 1200) % 1) * (w + 200) - 200;
      const g = ctx.createLinearGradient(sweep, 0, sweep + 200, 0);
      g.addColorStop(0, "rgb(255 255 255 / 0)");
      g.addColorStop(0.5, "rgb(255 255 255 / 0.06)");
      g.addColorStop(1, "rgb(255 255 255 / 0)");
      ctx.fillStyle = g;
      ctx.fillRect(0, TRACK_Y, w, TRACK_H);
      this.redraw();
    }
    ctx.restore();

    // Ticks and labels (12-hour): labelled majors ~78 px apart, minors down to ~7 px.
    const labelStep = LABEL_STEPS.find((s) => s * pps >= 78) ?? 21600;
    let minor = MINOR_FOR[labelStep];
    if (minor * pps < 7) minor = labelStep;
    ctx.font = `500 11px ${this.font}`;
    ctx.textBaseline = "middle";
    ctx.textAlign = "center";
    const phX = w / 2;
    const hovX = this.hoverX !== null && !this.drag ? this.hoverX : null;
    for (let t = Math.max(0, Math.ceil(a / minor) * minor); t <= Math.min(b, DAY); t += minor) {
      const x = Math.round(this.x(t)) + 0.5;
      const major = t % labelStep === 0;
      ctx.strokeStyle = major ? "rgb(255 255 255 / 0.22)" : "rgb(255 255 255 / 0.09)";
      ctx.beginPath();
      ctx.moveTo(x, major ? 20 : 23);
      ctx.lineTo(x, major ? TRACK_Y + 10 : 27);
      ctx.stroke();
      if (major) {
        if (Math.abs(x - phX) < 52 || (hovX !== null && Math.abs(x - hovX) < 52)) continue;
        const label = labelStep < 60 ? clock12(t, { seconds: true }) : t % 3600 === 0 ? clock12(t, { minutes: false }) : clock12(t);
        ctx.fillStyle = c.muted;
        ctx.fillText(label, x, 10);
      }
    }

    // Hover line + readout
    if (hovX !== null && Math.abs(hovX - phX) > 3) {
      const s = Math.min(Math.max(this.sec(hovX), 0), DAY - 1);
      ctx.fillStyle = "rgb(255 255 255 / 0.35)";
      ctx.fillRect(Math.round(hovX), 22, 1, H - 24);
      const label = hoverEv
        ? `${(hoverEv.types ?? ["motion"]).map((t) => TYPE_LABEL[t] ?? t).join(" + ")} · ${clock12(hoverEv.startSec)} · ${Math.max(1, hoverEv.endSec - hoverEv.startSec)}s`
        : this.now !== null && s > this.now
          ? clock12(s)
          : clock12(s, { seconds: span <= 3 * 3600 });
      pill(ctx, label, hovX, 10, w, "rgb(255 255 255 / 0.12)", c.text);
    }

    // The fixed playhead, with the time under it (the time being moved to while the timeline is moving).
    const moving = this.busy();
    ctx.fillStyle = "rgb(0 0 0 / 0.45)";
    ctx.fillRect(Math.round(phX) - 1.5, 21, 4, H - 22);
    ctx.fillStyle = moving ? c.warn : "#fff";
    ctx.fillRect(Math.round(phX) - 1, 21, 2, H - 22);
    const shown = moving || this.playhead === null ? this.center : this.playhead;
    pill(ctx, clock12(Math.min(Math.max(shown, 0), DAY - 1), { seconds: true }), phX, 10, w, moving ? c.warn : "#fff", "#111");
  }
}

// ---- drawing helpers ----------------------------------------------------------------------

function drawGlyph(ctx, type, cx, cy, size, color) {
  const d = GLYPHS[type];
  if (!d) return;
  glyphPaths[type] ??= new Path2D(d);
  const k = size / 24;
  ctx.save();
  ctx.translate(cx - size / 2, cy - size / 2);
  ctx.scale(k, k);
  ctx.strokeStyle = color;
  ctx.lineWidth = 2.4;
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  ctx.stroke(glyphPaths[type]);
  ctx.restore();
}

function roundRect(ctx, x, y, w, h, r) {
  ctx.beginPath();
  ctx.roundRect(x, y, w, h, r);
}

function pill(ctx, text, cx, cy, maxW, bg, fg) {
  ctx.font = `600 11px ${getComputedStyle(document.body).fontFamily}`;
  const tw = ctx.measureText(text).width;
  const pw = tw + 14;
  const x = Math.min(Math.max(cx - pw / 2, 0), maxW - pw);
  ctx.fillStyle = bg;
  roundRect(ctx, x, cy - 9, pw, 18, 9);
  ctx.fill();
  ctx.fillStyle = fg;
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.fillText(text, x + pw / 2, cy + 0.5);
}

function withAlpha(color, alpha) {
  const m = /^#([0-9a-f]{6})$/i.exec(color);
  if (!m) return color;
  const n = parseInt(m[1], 16);
  return `rgb(${n >> 16} ${(n >> 8) & 255} ${n & 255} / ${alpha})`;
}

function lighten(color) {
  const m = /^#([0-9a-f]{6})$/i.exec(color);
  if (!m) return color;
  const n = parseInt(m[1], 16);
  const ch = (v) => Math.min(255, Math.round(v + (255 - v) * 0.3));
  return `rgb(${ch(n >> 16)} ${ch((n >> 8) & 255)} ${ch(n & 255)})`;
}
