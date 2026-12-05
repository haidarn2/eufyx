// A day timeline on a canvas: 24/7 coverage, event marks, a draggable playhead, smooth zoom and pan.
//
// Times are seconds into the day (0 … 86400). The owner feeds data and the playhead position in and gets
// callbacks out: onSeek(sec, event) for a click, onScrub(sec) while the playhead is dragged, onScrubEnd(sec).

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
    this.view = [0, DAY];
    this.target = [0, DAY];
    this.ranges = [];
    this.events = [];
    this.playhead = null;
    this.highlight = null; // event id to highlight (the one playing)
    this.now = null; // seconds into the day that "now" is, when the day is today
    this.loading = false;
    this.hoverX = null;
    this.drag = null; // {mode: "pan"|"scrub"|"pinch", …}
    this.velocity = 0; // sec per ms, for pan inertia
    this.lastUserAt = 0;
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

  setPlayhead(sec, highlight = null) {
    if (this.drag?.mode === "scrub") return; // the finger owns the playhead while scrubbing
    if (sec === this.playhead && highlight === this.highlight) return;
    this.playhead = sec;
    this.highlight = highlight;
    // Follow playback when it runs off the edge, unless the viewer has just been moving the timeline.
    if (sec !== null && !this.drag && performance.now() - this.lastUserAt > 4000) {
      const [a, b] = this.target;
      const span = b - a;
      if (sec > a + span * 0.92 || sec < a) this.setView(sec - span * 0.3, span, true);
    }
    this.redraw();
  }

  /** Show `span` seconds starting at `a` (clamped to the day). */
  setView(a, span, animate = true) {
    span = Math.min(DAY, Math.max(MIN_SPAN, span));
    a = Math.min(Math.max(0, a), DAY - span);
    this.target = [a, a + span];
    if (!animate) this.view = [...this.target];
    this.redraw();
  }

  /** Zoom to `span`, keeping `center` (default: the playhead, else the middle) where it is on screen. */
  zoomTo(span, center) {
    const [a, b] = this.target;
    const c = center ?? (this.playhead !== null && this.playhead >= a && this.playhead <= b ? this.playhead : (a + b) / 2);
    const f = (c - a) / (b - a);
    span = Math.min(DAY, Math.max(MIN_SPAN, span));
    this.setView(c - f * span, span, true);
  }

  span() {
    return this.target[1] - this.target[0];
  }

  // ---- geometry ---------------------------------------------------------------------------

  x(sec) {
    const [a, b] = this.view;
    return ((sec - a) / (b - a)) * this.width;
  }

  sec(x) {
    const [a, b] = this.view;
    return a + (x / this.width) * (b - a);
  }

  localX(e) {
    return e.clientX - this.canvas.getBoundingClientRect().left;
  }

  eventAt(x) {
    const s = this.sec(x);
    const tol = (5 / this.width) * (this.view[1] - this.view[0]);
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

  // ---- interaction ------------------------------------------------------------------------

  bind() {
    const cv = this.canvas;
    cv.addEventListener("pointerdown", (e) => {
      cv.setPointerCapture(e.pointerId);
      this.pointers.set(e.pointerId, this.localX(e));
      this.velocity = 0;
      this.lastUserAt = performance.now();
      if (this.pointers.size === 2) {
        const [x1, x2] = [...this.pointers.values()];
        this.drag = { mode: "pinch", dist: Math.abs(x2 - x1) || 1, center: this.sec((x1 + x2) / 2), view: [...this.view] };
        return;
      }
      const x = this.localX(e);
      const ph = this.playhead !== null ? this.x(this.playhead) : -1e9;
      if (Math.abs(x - ph) <= 12) {
        this.drag = { mode: "scrub" };
        this.scrubTo(x);
      } else {
        this.drag = { mode: "pan", x0: x, view: [...this.view], moved: false, lastX: x, lastT: performance.now() };
      }
      this.redraw();
    });

    cv.addEventListener("pointermove", (e) => {
      const x = this.localX(e);
      this.hoverX = x;
      if (this.pointers.has(e.pointerId)) this.pointers.set(e.pointerId, x);
      const d = this.drag;
      if (!d) {
        const ph = this.playhead !== null ? this.x(this.playhead) : -1e9;
        cv.style.cursor = Math.abs(x - ph) <= 12 ? "ew-resize" : "pointer";
        return this.redraw();
      }
      this.lastUserAt = performance.now();
      if (d.mode === "pinch" && this.pointers.size === 2) {
        const [x1, x2] = [...this.pointers.values()];
        const span = ((d.view[1] - d.view[0]) * d.dist) / (Math.abs(x2 - x1) || 1);
        const f = (x1 + x2) / 2 / this.width;
        this.setView(d.center - f * span, span, false);
      } else if (d.mode === "scrub") {
        this.scrubTo(x);
      } else if (d.mode === "pan") {
        if (Math.abs(x - d.x0) > 4) d.moved = true;
        if (!d.moved) return;
        cv.style.cursor = "grabbing";
        const span = d.view[1] - d.view[0];
        this.setView(d.view[0] - ((x - d.x0) / this.width) * span, span, false);
        const now = performance.now();
        const dt = now - d.lastT;
        if (dt > 0) this.velocity = 0.8 * ((-(x - d.lastX) / this.width) * span) / dt + 0.2 * this.velocity;
        d.lastX = x;
        d.lastT = now;
      }
    });

    const end = (e) => {
      this.pointers.delete(e.pointerId);
      const d = this.drag;
      if (!d) return;
      if (d.mode === "pinch") {
        if (this.pointers.size === 0) this.drag = null;
        return;
      }
      this.drag = null;
      this.canvas.style.cursor = "pointer";
      const x = this.localX(e);
      if (d.mode === "scrub") {
        this.h.onScrubEnd?.(this.playhead);
      } else if (d.mode === "pan") {
        if (d.moved) {
          if (performance.now() - d.lastT > 80) this.velocity = 0; // let go after holding still
          this.redraw();
        } else if (e.type === "pointerup") {
          const ev = this.eventAt(x);
          this.h.onSeek?.(Math.min(Math.max(this.sec(x), 0), DAY - 1), ev);
        }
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
        this.lastUserAt = performance.now();
        const px = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? this.width : 1;
        const dx = e.deltaX * px;
        const dy = e.deltaY * px;
        const [a, b] = this.target;
        const span = b - a;
        if (Math.abs(dx) > Math.abs(dy) && !e.ctrlKey) {
          this.setView(a + (dx / this.width) * span, span, false); // trackpad swipe: pan
        } else {
          const c = this.sec(this.localX(e));
          const f = (c - a) / span;
          const ns = Math.min(DAY, Math.max(MIN_SPAN, span * Math.exp(dy * (e.ctrlKey ? 0.01 : 0.0018))));
          this.setView(c - f * ns, ns, true);
        }
      },
      { passive: false },
    );
  }

  scrubTo(x) {
    const s = Math.min(Math.max(this.sec(x), 0), DAY - 1);
    this.playhead = s;
    this.h.onScrub?.(s);
    this.redraw();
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
    // Inertia after a flung pan.
    if (!this.drag && Math.abs(this.velocity) > 1e-4) {
      const [a, b] = this.target;
      this.setView(a + this.velocity * dt, b - a, false);
      this.velocity *= Math.pow(0.92, dt / 16);
      moving = true;
    } else this.velocity = 0;
    // Ease the view towards its target (zoom steps glide instead of jumping).
    const k = 1 - Math.pow(1 - 0.3, dt / 16);
    for (let i = 0; i < 2; i++) {
      const d = this.target[i] - this.view[i];
      if (Math.abs(d) > (this.target[1] - this.target[0]) * 1e-4) {
        this.view[i] += d * k;
        moving = true;
      } else this.view[i] = this.target[i];
    }
    this.draw();
    if (moving) this.redraw();
  }

  draw() {
    const { ctx, width: w, c } = this;
    if (!w) return;
    ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
    ctx.clearRect(0, 0, w, H);
    const [a, b] = this.view;
    const span = b - a;
    const pps = w / span; // px per second

    // Track
    roundRect(ctx, 0, TRACK_Y, w, TRACK_H, 8);
    ctx.fillStyle = "rgb(255 255 255 / 0.035)";
    ctx.fill();
    ctx.save();
    roundRect(ctx, 0, TRACK_Y, w, TRACK_H, 8);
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
      // Hatching, clipped to the empty stretch so the slanted lines don't run into recorded time.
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
      // Its type's glyph, inside the mark once it's wide enough (zoomed in) and not crowding the last one.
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

    // Ticks and labels (12-hour).
    const labelStep = LABEL_STEPS.find((s) => s * pps >= 78) ?? 21600;
    let minor = MINOR_FOR[labelStep];
    if (minor * pps < 7) minor = labelStep;
    ctx.font = `500 11px ${this.font}`;
    ctx.textBaseline = "middle";
    ctx.textAlign = "center";
    const phX = this.playhead !== null ? this.x(this.playhead) : null;
    const hovX = this.hoverX !== null && !this.drag ? this.hoverX : null;
    for (let t = Math.ceil(a / minor) * minor; t <= b; t += minor) {
      const x = Math.round(this.x(t)) + 0.5;
      const major = t % labelStep === 0;
      ctx.strokeStyle = major ? "rgb(255 255 255 / 0.22)" : "rgb(255 255 255 / 0.09)";
      ctx.beginPath();
      ctx.moveTo(x, major ? 20 : 23);
      ctx.lineTo(x, 27);
      ctx.stroke();
      if (major) {
        // Leave room for the playhead / hover readouts.
        if ((phX !== null && Math.abs(x - phX) < 52) || (hovX !== null && Math.abs(x - hovX) < 52)) continue;
        const label = t % 3600 === 0 ? clock12(t, { minutes: false }) : clock12(t);
        ctx.fillStyle = c.muted;
        ctx.fillText(label, Math.min(Math.max(x, 22), w - 22), 10);
      }
    }

    // Hover line + readout
    if (hovX !== null && (phX === null || Math.abs(hovX - phX) > 3)) {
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

    // Playhead
    if (phX !== null && phX >= -10 && phX <= w + 10) {
      const scrub = this.drag?.mode === "scrub";
      ctx.fillStyle = "rgb(0 0 0 / 0.45)";
      ctx.fillRect(Math.round(phX) - 1.5, 21, 4, H - 22);
      ctx.fillStyle = scrub ? c.warn : "#fff";
      ctx.fillRect(Math.round(phX) - 1, 21, 2, H - 22);
      // Knob at the foot, a grab handle.
      ctx.beginPath();
      ctx.arc(Math.round(phX), H - 4, 4, 0, Math.PI * 2);
      ctx.fill();
      pill(ctx, clock12(this.playhead, { seconds: true }), phX, 10, w, scrub ? c.warn : "#fff", "#111");
    }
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
