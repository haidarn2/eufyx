// eufyX web — shared helpers: DOM, icons, API, preferences, formatting, toasts.

export const $ = (sel, root = document) => root.querySelector(sel);
export const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

/**
 * Hyperscript: h("div.card.on", {onclick, title, dataset:{sn}}, kid, [kids], "text").
 * Props: class, style (string or object), dataset, html (innerHTML), on* listeners, anything else as attribute
 * (false / null skips it, true sets it empty).
 */
export function h(tag, props, ...kids) {
  const [name, ...classes] = tag.split(".");
  const e = document.createElement(name || "div");
  if (classes.length) e.className = classes.join(" ");
  if (props && (typeof props !== "object" || props instanceof Node || Array.isArray(props))) {
    kids.unshift(props);
    props = null;
  }
  for (const [k, v] of Object.entries(props ?? {})) {
    if (v == null || v === false) continue;
    if (k === "class") e.className = [e.className, v].filter(Boolean).join(" ");
    else if (k === "style" && typeof v === "object") Object.assign(e.style, v);
    else if (k === "dataset") Object.assign(e.dataset, v);
    else if (k === "html") e.innerHTML = v;
    else if (k.startsWith("on") && typeof v === "function") e.addEventListener(k.slice(2), v);
    else if (k in e && typeof v !== "string" && k !== "list") e[k] = v;
    else e.setAttribute(k, v === true ? "" : String(v));
  }
  append(e, kids);
  return e;
}

function append(e, kids) {
  for (const k of kids) {
    if (k == null || k === false) continue;
    if (Array.isArray(k)) append(e, k);
    else e.append(k instanceof Node ? k : String(k));
  }
}

/** An element from an HTML string (icons and the like). */
export function frag(html) {
  const t = document.createElement("template");
  t.innerHTML = html.trim();
  return t.content.firstElementChild;
}

// ---- icons ---------------------------------------------------------------------------------------------
// The app's 24×24 line icons (Icons.kt): stroked paths; the indexes in `f` are filled.

const I = {
  check: { p: ["M5 12.5l4.5 4.5L19 7.5"] },
  close: { p: ["M6 6l12 12M18 6L6 18"] },
  back: { p: ["M15 5l-7 7 7 7"] },
  live: { p: ["M12 9.4a2.6 2.6 0 1 0 0 5.2a2.6 2.6 0 1 0 0 -5.2z", "M8.2 8.2a5.4 5.4 0 0 0 0 7.6M15.8 8.2a5.4 5.4 0 0 1 0 7.6M5.3 5.3a9.5 9.5 0 0 0 0 13.4M18.7 5.3a9.5 9.5 0 0 1 0 13.4"], f: [0] },
  joystick: { p: ["M6 19h12a1.5 1.5 0 0 0 1.5-1.5v-.5a2 2 0 0 0-2-2h-11a2 2 0 0 0-2 2v.5A1.5 1.5 0 0 0 6 19z", "M12 15V9.5", "M12 4a2.75 2.75 0 1 0 0 5.5a2.75 2.75 0 1 0 0-5.5z"] },
  replay: { p: ["M3.5 12a8.5 8.5 0 1 0 2.5-6", "M3.5 4.5v4.5H8"] },
  history: { p: ["M3.5 12a8.5 8.5 0 1 0 2.5-6", "M3.5 4.5v4.5H8", "M12 7.5V12l3 2"] },
  refresh: { p: ["M20 12a8 8 0 1 1-2.4-5.7", "M20 4.5v4.5h-4.5"] },
  camera: { p: ["M4 8.5A1.5 1.5 0 0 1 5.5 7h2.2L9.2 5h5.6l1.5 2h2.2A1.5 1.5 0 0 1 20 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z", "M12 9.6a3.4 3.4 0 1 0 0 6.8a3.4 3.4 0 1 0 0 -6.8z"] },
  sound: { p: ["M4 9.5h3.5L12 5.5v13l-4.5-4H4z", "M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"], f: [0] },
  mute: { p: ["M4 9.5h3.5L12 5.5v13l-4.5-4H4z", "M16 9.5l5 5M21 9.5l-5 5"], f: [0] },
  up: { p: ["M6 14.5l6-6 6 6"] },
  down: { p: ["M6 9.5l6 6 6-6"] },
  left: { p: ["M14.5 6l-6 6 6 6"] },
  right: { p: ["M9.5 6l6 6-6 6"] },
  home: { p: ["M4 11l8-7 8 7", "M6.5 9.5V20h4v-5h3v5h4V9.5"] },
  minus: { p: ["M5 12h14"] },
  plus: { p: ["M12 5v14M5 12h14"] },
  expand: { p: ["M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"] },
  collapse: { p: ["M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5"] },
  moon: { p: ["M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z"] },
  settings: { p: ["M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0 -6z", "M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"], sw: 1.8 },
  play: { p: ["M8 5.5v13a1 1 0 0 0 1.5.86l10.4-6.5a1 1 0 0 0 0-1.72L9.5 4.64A1 1 0 0 0 8 5.5z"], f: [0] },
  pause: { p: ["M6.5 5h4v14h-4zM13.5 5h4v14h-4z"], f: [0] },
  prevClip: { p: ["M6.5 5.5v13", "M18 6.3v11.4a.8.8 0 0 1-1.2.7L9.6 12.7a.8.8 0 0 1 0-1.4l7.2-5.7a.8.8 0 0 1 1.2.7z"], f: [1] },
  nextClip: { p: ["M17.5 5.5v13", "M6 6.3v11.4a.8.8 0 0 0 1.2.7l7.2-5.7a.8.8 0 0 0 0-1.4L7.2 5.6A.8.8 0 0 0 6 6.3z"], f: [1] },
  fastForward: { p: ["M3.5 6.6v10.8a.7.7 0 0 0 1.1.6L12 12.6a.7.7 0 0 0 0-1.2L4.6 6A.7.7 0 0 0 3.5 6.6z", "M12 6.6v10.8a.7.7 0 0 0 1.1.6l7.4-5.4a.7.7 0 0 0 0-1.2L13.1 6a.7.7 0 0 0-1.1.6z"], f: [0, 1] },
  edit: { p: ["M4.5 19.5h3.8L18.6 9.2a1.9 1.9 0 0 0 0-2.7l-1.1-1.1a1.9 1.9 0 0 0-2.7 0L4.5 15.7z", "M13.5 7l3.5 3.5"] },
  calendar: { p: ["M6.5 5.5h11A2.5 2.5 0 0 1 20 8v9.5a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 17.5V8a2.5 2.5 0 0 1 2.5-2.5z", "M4 10h16M8.5 3.5v4M15.5 3.5v4"] },
  lock: { p: ["M7.5 10.5h9A2.5 2.5 0 0 1 19 13v5a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 5 18v-5a2.5 2.5 0 0 1 2.5-2.5z", "M8 10.5V8a4 4 0 0 1 8 0v2.5M12 14.5v2"] },
  base: { p: ["M6.5 12h11a2.5 2.5 0 0 1 2.5 2.5v2.5a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 17v-2.5A2.5 2.5 0 0 1 6.5 12z", "M8 15.8h.01M12 15.8h.01M8.5 8.5a5 5 0 0 1 7 0M6 6a8.5 8.5 0 0 1 12 0"] },
  plug: { p: ["M9 3v5M15 3v5M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0zM12 17v4"] },
  person: { p: ["M12 3.8a3.2 3.2 0 1 0 0 6.4a3.2 3.2 0 1 0 0 -6.4z", "M5.5 20a6.5 6.5 0 0 1 13 0"] },
  vehicle: { p: ["M5 16.8H3.5v-3.4c0-.8.5-1.5 1.3-1.7l2-.6 2.4-3.4c.4-.5 1-.8 1.6-.8h4.6c.6 0 1.2.3 1.6.8l2.7 3.4 1.5.4c.8.2 1.3.9 1.3 1.7v3.6H19M9 16.8h6M9 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M19 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M8.4 11.2h10.4M13.2 7.3v3.9"] },
  pet: { p: ["M5 9.5L6 3.8l4.2 3.1a8 8 0 0 1 3.6 0L18 3.8l1 5.7c.7 1.1 1 2.4 1 3.7 0 4.2-3.6 6.8-8 6.8s-8-2.6-8-6.8c0-1.3.3-2.6 1-3.7zM9.2 13.2h.01M14.8 13.2h.01"] },
  motion: { p: ["M4.5 19.5c-.5-7.6 4.2-13.4 13-14.5.6 8.6-4.8 14-13 14.5zM4.5 19.5l8-8M16 17h4M18 20.5h2.5"] },
  wifi: { p: ["M2.5 9a14 14 0 0 1 19 0", "M5.5 12.3a9.5 9.5 0 0 1 13 0", "M8.6 15.6a5 5 0 0 1 6.8 0", "M12 19.2h.01"] },
  globe: { p: ["M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0 -17z", "M3.5 12h17", "M12 3.5c2.4 2.3 3.6 5.1 3.6 8.5s-1.2 6.2-3.6 8.5c-2.4-2.3-3.6-5.1-3.6-8.5s1.2-6.2 3.6-8.5z"] },
  bell: { p: ["M6.5 16.5V11a5.5 5.5 0 0 1 11 0v5.5l1.5 1.8h-14z", "M10 20.8h4"] },
  cams: { p: ["M3.5 7.5A1.5 1.5 0 0 1 5 6h9.5A1.5 1.5 0 0 1 16 7.5v9a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5z", "M16 10.5l4.5-2.5v8l-4.5-2.5"] },
  eye: { p: ["M2.5 12s3.5-6.5 9.5-6.5S21.5 12 21.5 12s-3.5 6.5-9.5 6.5S2.5 12 2.5 12z", "M12 9.2a2.8 2.8 0 1 0 0 5.6a2.8 2.8 0 1 0 0 -5.6z"] },
  eyeOff: { p: ["M3.5 3.5l17 17", "M10.4 5.6A9.7 9.7 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a16.8 16.8 0 0 1-2.7 3.5", "M6.7 6.7C4 8.4 2.5 12 2.5 12s3.5 6.5 9.5 6.5c1.7 0 3.2-.5 4.5-1.2", "M10 10a2.8 2.8 0 0 0 4 4"] },
  mail: { p: ["M5 5.5h14A1.5 1.5 0 0 1 20.5 7v10a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 17V7A1.5 1.5 0 0 1 5 5.5z", "M4 7l8 6 8-6"] },
  key: { p: ["M7.5 8.5a3.5 3.5 0 1 0 0 7a3.5 3.5 0 1 0 0 -7z", "M11 12h9.5M17.5 12v3M20.5 12v2.5"] },
  power: { p: ["M12 3.5v8", "M7.2 6.6a7.5 7.5 0 1 0 9.6 0"], sw: 2.4 },
  target: { p: ["M12 5a7 7 0 1 0 0 14a7 7 0 1 0 0 -14z", "M12 9.8a2.2 2.2 0 1 0 0 4.4a2.2 2.2 0 1 0 0 -4.4z", "M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3"] },
  bookmark: { p: ["M6.5 4h11v16l-5.5-4-5.5 4z", "M12 7.5v5M9.5 10h5"] },
  trash: { p: ["M5 7h14M10 7V5h4v2M7 7l1 13h8l1-13"] },
  logout: { p: ["M10 4H6.5A2.5 2.5 0 0 0 4 6.5v11A2.5 2.5 0 0 0 6.5 20H10", "M15 16l4-4-4-4M19 12H9"] },
  more: { p: ["M12 5.2h.01M12 12h.01M12 18.8h.01"], sw: 3.2 },
  stats: { p: ["M4 19.5h16", "M7 16v-4M11 16V8M15 16v-6M19 16V5"] },
  panel: { p: ["M5 4.5h14A1.5 1.5 0 0 1 20.5 6v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5z", "M14.5 4.5v15"] },
  info: { p: ["M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0 -17z", "M12 11v5.5M12 7.8h.01"] },
};

export const iconNames = Object.keys(I);

/** SVG markup for an icon. */
export function icon(name, cls = "") {
  const d = I[name];
  if (!d) return "";
  const paths = d.p
    .map((p, i) => (d.f?.includes(i) ? `<path d="${p}" fill="currentColor" stroke="none"/>` : `<path d="${p}"/>`))
    .join("");
  return `<svg class="ic${cls ? ` ${cls}` : ""}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${d.sw ?? 2}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${paths}</svg>`;
}
export const ic = (name, cls) => frag(icon(name, cls));

/** The house mark beside the wordmark. */
export function brandMark() {
  return h("span.brand-mark", { "aria-hidden": "true", html: icon("home") });
}
/** "eufyX": the capital X in the accent colour. */
export function wordmark() {
  return h("span.wordmark", "eufy", h("span.wordmark-x", "X"));
}

// ---- event types ---------------------------------------------------------------------------------------

export const EVENT_TYPES = ["person", "vehicle", "pet", "motion"];
export const EVENT_LABEL = { person: "Person", vehicle: "Vehicle", pet: "Pet", motion: "Motion" };
export const typesOf = (e) => (e.types?.length ? e.types : ["motion"]);

// ---- API -----------------------------------------------------------------------------------------------

export async function api(path, body) {
  const res = await fetch(
    path,
    body === undefined ? {} : { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) },
  );
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw Object.assign(new Error(data.error || `${res.status} ${res.statusText}`), { name: data.name || "Error", status: res.status });
  return data;
}

export const wsUrl = (p) => `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}${p}`;
export const enc = encodeURIComponent;

// ---- preferences (localStorage, every access guarded) -------------------------------------------------

const PREFIX = "eufy-fix.";
export const prefs = {
  get(key, def) {
    try {
      const v = localStorage.getItem(PREFIX + key);
      if (v == null) return def;
      try {
        return JSON.parse(v);
      } catch {
        return v; // older plain-string values ("low-latency", "both")
      }
    } catch {
      return def;
    }
  },
  set(key, value) {
    try {
      localStorage.setItem(PREFIX + key, JSON.stringify(value));
    } catch {}
  },
};

// ---- time and text -------------------------------------------------------------------------------------

export const DAY = 86400;
export const pad2 = (n) => String(n).padStart(2, "0");
export const isoDay = (d = new Date()) => `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
export const dayStartOf = (iso) => new Date(`${iso}T00:00:00`).getTime() / 1000;
export const compactDay = (iso) => iso.replaceAll("-", "");
export function shiftDay(iso, n) {
  const d = new Date(`${iso}T12:00:00`);
  d.setDate(d.getDate() + n);
  return isoDay(d);
}
export const todayIso = () => isoDay(new Date());

/** 12-hour clock for a second of the day: "3:30 PM", "3:30:15 PM" (seconds), "3 PM" (minutes: false). */
export function clock12(sec, { seconds = false, minutes = true } = {}) {
  sec = Math.floor(((sec % DAY) + DAY) % DAY);
  const h24 = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  const hh = h24 % 12 || 12;
  const ap = h24 < 12 ? "AM" : "PM";
  if (seconds) return `${hh}:${pad2(m)}:${pad2(s)} ${ap}`;
  if (!minutes) return `${hh} ${ap}`;
  return `${hh}:${pad2(m)} ${ap}`;
}

/** Epoch ms → 12-hour wall clock. */
export function clockOf(ms, seconds = true) {
  const d = new Date(ms);
  return clock12(d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds(), { seconds });
}

/** "Today", "Yesterday", "Thu, Dec 4". */
export function dayLabel(iso) {
  if (iso === todayIso()) return "Today";
  if (iso === shiftDay(todayIso(), -1)) return "Yesterday";
  return new Date(`${iso}T12:00:00`).toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" });
}
/** "Today · Dec 5", "Thu, Dec 4". */
export function dayTitle(iso) {
  const l = dayLabel(iso);
  if (l === "Today" || l === "Yesterday") return `${l} · ${shortDate(iso)}`;
  return l;
}
/** "Dec 4" (this year) or "Dec 4, 2025". */
export function shortDate(iso) {
  const d = new Date(`${iso}T12:00:00`);
  return d.toLocaleDateString(undefined, d.getFullYear() === new Date().getFullYear() ? { month: "short", day: "numeric" } : { month: "short", day: "numeric", year: "numeric" });
}
export const hourLabel = (hr) => (hr === 0 ? "12 AM" : hr < 12 ? `${hr} AM` : hr === 12 ? "12 PM" : `${hr - 12} PM`);
export const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
/** "0:12", "1:05". */
export function duration(s) {
  s = Math.max(0, Math.round(s));
  return `${Math.floor(s / 60)}:${pad2(s % 60)}`;
}
/** Epoch seconds (or ms) as a local date and time; other text as it is. */
export function dateText(v) {
  const n = Number(String(v).trim());
  if (!Number.isFinite(n) || n <= 0 || !/^\d+$/.test(String(v).trim())) return String(v);
  const ms = n > 1e11 ? n : n * 1000;
  return new Date(ms).toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });
}

// ---- small UI pieces -----------------------------------------------------------------------------------

/** Four signal bars, as many lit as the signal is strong; `rssi` null: offline (none lit, and a small cross). */
export function signalBars(rssi) {
  const bars = rssi == null ? 0 : rssi >= -50 ? 4 : rssi >= -60 ? 3 : rssi >= -70 ? 2 : 1;
  const rects = [0, 1, 2, 3]
    .map((i) => {
      const hgt = 16 * (0.3 + (0.7 * (i + 1)) / 4);
      return `<rect x="${i * 4 + 0.6}" y="${16 - hgt}" width="2.8" height="${hgt}" rx="0.9" fill="currentColor"${i < bars ? "" : ' opacity="0.28"'}/>`;
    })
    .join("");
  const cross = rssi == null ? '<path d="M2.6 2.6l4 4M6.6 2.6l-4 4" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>' : "";
  const label = rssi == null ? "Offline: no signal" : `Signal ${rssi} dBm`;
  return h("span.sig", { title: label, role: "img", "aria-label": label, html: `<svg viewBox="0 0 16 16" aria-hidden="true">${rects}${cross}</svg>` });
}

/** Battery glyph and percent (amber at 20% and under). */
export function batteryBadge(pct) {
  const w = Math.max(1, (Math.min(100, Math.max(0, pct)) / 100) * 11);
  return h(
    "span.batt",
    { class: pct <= 20 ? "low" : "", title: `Battery ${pct}%` },
    frag(`<svg viewBox="0 0 20 10" aria-hidden="true"><rect x="0.8" y="0.8" width="16" height="8.4" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.6"/><rect x="17.8" y="3" width="1.6" height="4" rx=".6" fill="currentColor"/><rect x="2.8" y="2.8" width="${w.toFixed(1)}" height="4.4" rx="1" fill="currentColor"/></svg>`),
    h("span", `${pct}%`),
  );
}

/** A spinner (CSS). */
export const spinner = (cls = "") => h(`span.spin${cls ? `.${cls}` : ""}`, { "aria-hidden": "true" });

// ---- toasts --------------------------------------------------------------------------------------------

let toastBox;
/** A short note at the bottom of the window; `action` adds a button. */
export function toast(text, { action, onAction, timeout = 5000, kind = "" } = {}) {
  toastBox ??= document.body.appendChild(h("div.toasts", { role: "status", "aria-live": "polite" }));
  const t = h(`div.toast${kind ? `.${kind}` : ""}`, h("span", text));
  if (action) {
    t.append(
      h("button.toast-btn", {
        onclick: () => {
          onAction?.();
          close();
        },
      }, action),
    );
  }
  const close = () => {
    t.classList.add("out");
    setTimeout(() => t.remove(), 250);
  };
  toastBox.append(t);
  if (timeout) setTimeout(close, timeout);
  return close;
}

/** A modal dialog (native <dialog>): returns {dialog, close}. */
export function modal(title, body, actions = []) {
  const d = h("dialog.modal", h("h2.modal-title", title), body, h("div.modal-actions", actions));
  document.body.append(d);
  d.addEventListener("close", () => d.remove());
  d.addEventListener("click", (e) => {
    if (e.target === d) d.close();
  });
  d.showModal();
  return { dialog: d, close: () => d.close() };
}

/** Prefer reduced motion. */
export const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
