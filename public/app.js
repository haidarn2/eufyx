// eufy-fix web UI — talks only to the local server (REST + two WebSockets).

import { Timeline, clock12, DAY } from "./timeline.js";

const $ = (sel) => document.querySelector(sel);

// Line icons (24×24, stroked with the text colour). <x data-icon="name"> gets one at start-up; icon(name)
// returns the markup; label(btn, name, text) sets an icon + text label.
const ICONS = {
  close: '<path d="M6 6l12 12M18 6L6 18"/>',
  expand: '<path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/>',
  collapse: '<path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5"/>',
  live: '<circle cx="12" cy="12" r="2.6" fill="currentColor"/><path d="M8.2 8.2a5.4 5.4 0 0 0 0 7.6M15.8 8.2a5.4 5.4 0 0 1 0 7.6M5.3 5.3a9.5 9.5 0 0 0 0 13.4M18.7 5.3a9.5 9.5 0 0 1 0 13.4"/>',
  history: '<path d="M3.5 12a8.5 8.5 0 1 0 2.5-6"/><path d="M3.5 4.5v4.5H8"/><path d="M12 7.5V12l3 2"/>',
  refresh: '<path d="M20 12a8 8 0 1 1-2.4-5.7"/><path d="M20 4.5v4.5h-4.5"/>',
  logout: '<path d="M10 4H6.5A2.5 2.5 0 0 0 4 6.5v11A2.5 2.5 0 0 0 6.5 20H10"/><path d="M15 16l4-4-4-4M19 12H9"/>',
  camera: '<path d="M4 8.5A1.5 1.5 0 0 1 5.5 7h2.2L9.2 5h5.6l1.5 2h2.2A1.5 1.5 0 0 1 20 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z"/><circle cx="12" cy="13" r="3.4"/>',
  sound: '<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z" fill="currentColor"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"/>',
  mute: '<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z" fill="currentColor"/><path d="M16 9.5l5 5M21 9.5l-5 5"/>',
  up: '<path d="M6 14.5l6-6 6 6"/>',
  down: '<path d="M6 9.5l6 6 6-6"/>',
  left: '<path d="M14.5 6l-6 6 6 6"/>',
  right: '<path d="M9.5 6l6 6-6 6"/>',
  home: '<path d="M4 11l8-7 8 7"/><path d="M6.5 9.5V20h4v-5h3v5h4V9.5"/>',
  minus: '<path d="M5 12h14"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  bookmark: '<path d="M6.5 4h11v16l-5.5-4-5.5 4z"/><path d="M12 7.5v5M9.5 10h5"/>',
  target: '<circle cx="12" cy="12" r="7"/><circle cx="12" cy="12" r="2.2"/><path d="M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3"/>',
  trash: '<path d="M5 7h14M10 7V5h4v2M7 7l1 13h8l1-13"/>',
  person: '<circle cx="12" cy="7" r="3.2"/><path d="M5.5 20a6.5 6.5 0 0 1 13 0"/>',
  vehicle: '<path d="M5 16.8H3.5v-3.4c0-.8.5-1.5 1.3-1.7l2-.6 2.4-3.4c.4-.5 1-.8 1.6-.8h4.6c.6 0 1.2.3 1.6.8l2.7 3.4 1.5.4c.8.2 1.3.9 1.3 1.7v3.6H19M9 16.8h6M9 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M19 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M8.4 11.2h10.4M13.2 7.3v3.9"/>',
  pet: '<path d="M5 9.5L6 3.8l4.2 3.1a8 8 0 0 1 3.6 0L18 3.8l1 5.7c.7 1.1 1 2.4 1 3.7 0 4.2-3.6 6.8-8 6.8s-8-2.6-8-6.8c0-1.3.3-2.6 1-3.7zM9.2 13.2h.01M14.8 13.2h.01"/>',
  motion: '<path d="M4.5 19.5c-.5-7.6 4.2-13.4 13-14.5.6 8.6-4.8 14-13 14.5zM4.5 19.5l8-8M16 17h4M18 20.5h2.5"/>',
};
const icon = (name) =>
  `<svg class="ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name] ?? ""}</svg>`;
function label(btn, name, text) {
  btn.innerHTML = `${icon(name)}${text ? `<span>${text}</span>` : ""}`;
}
for (const el of document.querySelectorAll("[data-icon]")) {
  const text = el.textContent.trim();
  if (el.tagName === "BUTTON") label(el, el.dataset.icon, text);
  else el.innerHTML = icon(el.dataset.icon);
}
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

// Home: camera cards with each camera's latest event picture, other devices, and today's activity.
const WIRED_MODELS = new Set(["T8172", "T8600"]); // mains powered: their battery reading means nothing

/** "offline" (no link to the HomeBase: it reports no Wi-Fi at all), "off" (switched off in eufy), or "on". */
function camState(d) {
  const p = d.properties ?? {};
  if (typeof p.wifiRssi === "number" && p.wifiRssi <= -100) return "offline";
  return p.enabled === false ? "off" : "on";
}

async function loadDevices() {
  const grid = $("#cameras");
  if (!grid.children.length || grid.querySelector(".grid-msg")) grid.innerHTML = Array.from({ length: 6 }, () => '<div class="cam cam-skel"><div class="thumb"><div class="skel"></div></div><div class="meta"><span class="skel-line"></span><span class="skel-line short"></span></div></div>').join("");
  let devices;
  try {
    devices = await api("/api/devices");
  } catch (e) {
    grid.innerHTML = "";
    grid.append(gridMsg(`Couldn't load devices: ${e.message}`));
    return;
  }
  devices.sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  devicesBySn = new Map(devices.map((d) => [d.sn, d]));

  const cams = devices.filter((d) => d.canLive || d.canSnapshot);
  const others = devices.filter((d) => !(d.canLive || d.canSnapshot));
  const n = (st) => cams.filter((d) => camState(d) === st).length;
  $("#cam-summary").textContent = cams.length
    ? [`${cams.length} camera${cams.length === 1 ? "" : "s"}`, `${n("on")} on`, n("off") && `${n("off")} off`, n("offline") && `${n("offline")} offline`].filter(Boolean).join(" · ")
    : "";

  grid.replaceChildren(...cams.map(cameraCard));
  if (!cams.length) grid.append(gridMsg("No cameras on this account."));
  $("#others").replaceChildren(...others.map(deviceTile));
  $("#others").previousElementSibling.hidden = !others.length;
  for (const c of cams) loadThumb(c.sn);
  loadActivity();
}

function gridMsg(text) {
  const p = document.createElement("p");
  p.className = "grid-msg";
  p.textContent = text;
  return p;
}

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

/** Wi-Fi bars 1–4 from RSSI (dBm). */
function wifiBars(rssi) {
  return rssi >= -50 ? 4 : rssi >= -60 ? 3 : rssi >= -70 ? 2 : 1;
}
function wifiIcon(bars) {
  return `<svg class="ic wifi" viewBox="0 0 24 24" aria-hidden="true">${[0, 1, 2, 3].map((i) => `<rect x="${3 + i * 5}" y="${17 - i * 4}" width="3.2" height="${4 + i * 4}" rx="1" fill="currentColor"${i < bars ? "" : ' opacity="0.28"'}/>`).join("")}</svg>`;
}
function batteryIcon(pct) {
  const w = Math.max(1.5, Math.round((Math.min(100, pct) / 100) * 130) / 10);
  return `<svg class="ic batt" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><rect x="2.5" y="7" width="17" height="10" rx="2.4"/><path d="M21.5 10.5v3" stroke-linecap="round"/><rect x="4.5" y="9" width="${w}" height="6" rx="1" fill="currentColor" stroke="none"/></svg>`;
}
const PLUG_ICON = '<svg class="ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 3v5M15 3v5M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0zM12 17v4"/></svg>';

function cameraCard(d) {
  const state = camState(d);
  const off = state !== "on";
  const card = el("article", `cam${off ? ` off ${state}` : ""}`);
  card.dataset.sn = d.sn;

  const thumb = el("div", "thumb");
  const img = el("img", "shot");
  img.alt = "";
  img.decoding = "async";
  thumb.append(el("div", "skel"), img, el("span", "thumb-msg"));

  const top = el("div", "thumb-top");
  if (off) top.append(el("span", `chip chip-${state}`, state === "offline" ? "Offline" : "Off"));
  top.append(el("span", "spacer"));
  const snap = el("button", "snap");
  snap.innerHTML = icon("camera");
  snap.title = off ? `The camera is ${state}` : "Take a fresh snapshot (wakes the camera)";
  snap.setAttribute("aria-label", "Take a fresh snapshot");
  snap.disabled = off;
  snap.addEventListener("click", (e) => {
    e.stopPropagation();
    loadThumb(d.sn, true, snap);
  });
  top.append(snap);
  thumb.append(top);

  if (d.canLive) {
    thumb.title = off ? `Camera is ${state}: open its recordings` : "Open live view";
    thumb.addEventListener("click", () => openPlayer(d.sn, { tab: off ? "playback" : "live" }));
    const actions = el("div", "thumb-actions");
    for (const [tab, ic, text] of off ? [["playback", "history", "Recordings"]] : [["live", "live", "Live"], ["playback", "history", "Playback"]]) {
      const b = el("button", `thumb-btn${tab === "live" ? " primary" : ""}`);
      label(b, ic, text);
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        openPlayer(d.sn, { tab });
      });
      actions.append(b);
    }
    thumb.append(actions);
  }

  const meta = el("div", "meta");
  const line1 = el("div", "meta-row");
  const name = el("span", "name", d.name);
  name.title = `${d.name} · ${d.model}`;
  line1.append(el("span", `cam-dot${off ? ` ${state}` : ""}`), name);
  const stats = el("span", "stats");
  const p = d.properties ?? {};
  if (!off && typeof p.wifiRssi === "number" && p.wifiRssi > -100) {
    const s = el("span", "stat");
    s.innerHTML = wifiIcon(wifiBars(p.wifiRssi));
    s.title = `Wi-Fi ${p.wifiRssi} dBm`;
    stats.append(s);
  }
  if (WIRED_MODELS.has(d.model)) {
    const s = el("span", "stat");
    s.innerHTML = PLUG_ICON;
    s.title = "Wired power";
    stats.append(s);
  } else if (typeof p.battery === "number") {
    const s = el("span", `stat${p.battery <= 20 ? " low" : ""}`);
    s.innerHTML = `${batteryIcon(p.battery)}<span>${p.battery}%</span>`;
    s.title = `Battery ${p.battery}%`;
    stats.append(s);
  }
  line1.append(stats);
  const line2 = el("div", "meta-sub", state === "offline" ? "Offline: not connected to the HomeBase" : off ? "Switched off" :" ");
  line2.dataset.off = off ? "1" : "";
  meta.append(line1, line2);
  card.append(thumb, meta);
  return card;
}

const DEVICE_ICONS = {
  lock: '<svg class="ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="10.5" width="14" height="10" rx="2.5"/><path d="M8 10.5V8a4 4 0 0 1 8 0v2.5M12 14.5v2"/></svg>',
  base: '<svg class="ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="12" width="16" height="7.5" rx="2.5"/><path d="M8 15.8h.01M12 15.8h.01M8.5 8.5a5 5 0 0 1 7 0M6 6a8.5 8.5 0 0 1 12 0"/></svg>',
  chip: '<svg class="ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="5" y="5" width="14" height="14" rx="3"/></svg>',
};

function deviceTile(d) {
  const tile = el("div", "device");
  const kind = d.capabilities?.includes("lock") ? "lock" : d.deviceClass === "homebase" ? "base" : "chip";
  const ic = el("span", "device-ic");
  ic.innerHTML = DEVICE_ICONS[kind];
  const text = el("div", "device-text");
  text.append(el("span", "name", d.name));
  const p = d.properties ?? {};
  const bits = [kind === "lock" ? "Smart lock" : kind === "base" ? "HomeBase" : d.deviceClass, d.model];
  if (typeof p.battery === "number") bits.push(`${p.battery}%`);
  text.append(el("span", "sub", d.error ? `error: ${d.error}` : bits.join(" · ")));
  tile.append(ic, text);
  return tile;
}

/** "2026-12-05 05:53:48" (station local) → "today, 5:53 AM" / "yesterday, 4:20 PM" / "Nov 30, 10:49 AM". */
function whenLabel(stamp) {
  const m = /^(\d{4}-\d{2}-\d{2}) (\d{2}):(\d{2})/.exec(stamp ?? "");
  if (!m) return "";
  const t = clock12(Number(m[2]) * 3600 + Number(m[3]) * 60, { minutes: true });
  const day = dateLabel(m[1]);
  if (day === "Today" || day === "Yesterday") return `${day.toLowerCase()}, ${t}`;
  return `${new Date(`${m[1]}T12:00:00`).toLocaleDateString(undefined, { month: "short", day: "numeric" })}, ${t}`;
}

async function loadThumb(sn, live = false, btn) {
  const card = document.querySelector(`.cam[data-sn="${CSS.escape(sn)}"]`);
  if (!card) return;
  const thumb = card.querySelector(".thumb");
  const img = thumb.querySelector(".shot");
  const msg = thumb.querySelector(".thumb-msg");
  const sub = card.querySelector(".meta-sub");
  if (btn) btn.disabled = true;
  if (live) thumb.classList.add("capturing");
  try {
    let res = await fetch(`/api/devices/${encodeURIComponent(sn)}/${live ? "snapshot?live=1" : "thumb"}`);
    if (!res.ok && !live) res = await fetch(`/api/devices/${encodeURIComponent(sn)}/snapshot`); // a push thumbnail, if one came in
    if (!res.ok) {
      const { error } = await res.json().catch(() => ({}));
      if (live) msg.textContent = error || "Couldn't take a snapshot";
      else if (!thumb.classList.contains("loaded")) {
        msg.textContent = "No picture yet";
        thumb.classList.add("empty");
      }
      return;
    }
    const at = res.headers.get("x-event-time");
    const url = URL.createObjectURL(await res.blob());
    await new Promise((ok) => {
      img.onload = img.onerror = ok;
      img.src = url;
    });
    const prev = thumb.dataset.objUrl;
    thumb.dataset.objUrl = url;
    if (prev) URL.revokeObjectURL(prev);
    // A dual-lens camera's picture is both lenses stacked: the card shows the wide (top) one.
    thumb.classList.toggle("dual", img.naturalHeight > img.naturalWidth * 0.9);
    thumb.classList.add("loaded");
    thumb.classList.remove("empty");
    msg.textContent = "";
    if (!sub.dataset.off) {
      if (live) sub.textContent = "Snapshot just now";
      else if (at) sub.textContent = `Last event ${whenLabel(at)}`;
    }
  } catch {
    if (!thumb.classList.contains("loaded")) msg.textContent = "No picture yet";
  } finally {
    thumb.classList.remove("capturing");
    if (btn) btn.disabled = false;
  }
}

$("#refresh").addEventListener("click", loadDevices);

// ---- Today's activity: every camera's recorded events, from the HomeBase ------------------------

let activityTimer = 0;
async function loadActivity() {
  clearTimeout(activityTimer);
  activityTimer = setTimeout(loadActivity, 120_000);
  const list = $("#activity");
  const empty = $("#activity-empty");
  const day = isoDay(new Date());
  if (!list.children.length) list.innerHTML = Array.from({ length: 6 }, () => '<li class="feed-skel"><span class="skel-dot"></span><span class="skel-line"></span></li>').join("");
  let events;
  try {
    ({ events } = await api(`/api/activity?date=${day.replaceAll("-", "")}`));
  } catch (e) {
    if (list.querySelector(".feed-skel")) list.replaceChildren();
    empty.hidden = !!list.children.length;
    empty.textContent = `Couldn't load today's activity: ${e.message}`;
    return;
  }
  $("#activity-count").textContent = events.length ? `${events.length} event${events.length === 1 ? "" : "s"}` : "";
  empty.hidden = !!events.length;
  empty.textContent = "Nothing recorded yet today.";
  list.replaceChildren(...events.slice(0, 150).map((e) => activityItem(e, day)));
}

function activityItem(e, day) {
  const li = el("li");
  const b = el("button", "feed-item");
  const types = e.types?.length ? e.types : ["motion"];
  const names = types.map((t) => EVENT_LABEL[t] ?? t);
  const cam = devicesBySn.get(e.sn)?.name ?? e.sn;
  b.innerHTML = `<span class="feed-ic t-${types[0]}">${icon(types[0])}</span><span class="feed-text"><span class="feed-title"></span><span class="feed-sub"></span></span><time></time>`;
  b.querySelector(".feed-title").textContent = names.join(" · ");
  b.querySelector(".feed-sub").textContent = cam;
  b.querySelector("time").textContent = clock12(e.startSec, { minutes: true });
  b.title = `${cam}: ${names.join(", ")} at ${clock12(e.startSec, { seconds: true })}, ${Math.max(1, e.endSec - e.startSec)} s. Click to play it.`;
  b.addEventListener("click", () => openPlayer(e.sn, { tab: "playback", event: { day, id: e.id } }));
  li.append(b);
  return li;
}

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

function setPill(pill, up) {
  pill.classList.toggle("up", up);
  pill.classList.toggle("down", !up);
  pill.title = up ? "Live events: connected" : "Live events: disconnected (pictures and activity still refresh on their own)";
}

function onDeviceEvent({ event }) {
  const sn = event.deviceSn ?? event.sn;
  console.debug("[event]", event.eventName, sn, event);
  // A detection: flash the card, then pick up the new picture and the finished recording.
  const card = sn && document.querySelector(`.cam[data-sn="${CSS.escape(sn)}"]`);
  if (card && /motion|person|doorbell|ring|pet|vehicle|face/i.test(event.eventName)) {
    card.classList.add("flash");
    setTimeout(() => card.classList.remove("flash"), 4000);
    setTimeout(() => loadThumb(sn), 4000);
    setTimeout(() => loadThumb(sn), 30_000);
    setTimeout(loadActivity, 45_000);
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
      if (!msg.codecs.audio) $("#player-sound").disabled = true;
      this.onStatus(`buffering… (${[msg.codecs.video, msg.codecs.audio].filter(Boolean).join(", ")})`);
      this.setupMse(msg.codecs);
    } else if (msg.type === "error") {
      if (!this.playback && liveErrorFallback(msg)) return;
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

  /**
   * `playback: {t, speed, audio}` streams the HomeBase's 24/7 recording from unix second `t` instead of live;
   * then seek() / setSpeed() / setAudio() / pause() / resume() steer it without reconnecting.
   */
  start(sn, { playback = null, keepRetries = false } = {}) {
    const retries = this.retries;
    this.stop();
    if (keepRetries) this.retries = retries;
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
      ? `/ws/playback?sn=${encodeURIComponent(sn)}&t=${Math.floor(playback.t)}&speed=${playback.speed ?? 1}&audio=${playback.audio ? 1 : 0}`
      : `/ws/live?mode=frames&sn=${encodeURIComponent(sn)}`;
    const ws = (this.ws = new WebSocket(wsUrl(path)));
    ws.binaryType = "arraybuffer";
    ws.onmessage = (ev) => (typeof ev.data === "string" ? this.onControl(JSON.parse(ev.data)) : this.onMedia(ev.data));
    ws.onclose = () => {
      if (this.ws !== ws || this.failed) return;
      if (!this.playback && this.reconnect(sn)) return;
      this.onStatus(this.firstShown ? "stream ended" : "connection closed");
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
      if (!this.playback && liveErrorFallback(msg)) return;
      this.fail(`camera error: ${msg.error}${msg.stage ? ` (${msg.stage})` : ""}`);
    } else if (msg.type === "flush") {
      // A seek: drop decoded and in-flight frames of the old position; the next frame is a keyframe.
      for (const f of this.queue) f.close();
      this.queue = [];
      if (this.decoderConfig) this.makeDecoder();
      this.base = null;
      this.lateness = [];
      this.audioNext = 0;
      this.position = null;
      this.onFlush?.();
    } else if (msg.type === "ended") {
      if (!this.playback) return; // live: the close that follows reconnects
      this.ended = true;
      this.onStatus("end of the recording");
      this.onEnded?.();
    }
  }

  send(msg) {
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(msg));
  }

  /** Playback: jump to recorded time `ms` (epoch ms). `hold` shows that frame and stays paused (scrubbing). */
  seek(ms, hold = false) {
    this.send({ type: "seek", t: Math.floor(ms), hold });
  }

  setSpeed(v) {
    this.playback && (this.playback.speed = v);
    this.send({ type: "speed", value: v });
  }

  /** Playback sound: the server switches to the HomeBase's audio feed (1× only). */
  setAudio(on) {
    this.setMuted(!on);
    this.playback && (this.playback.audio = on);
    this.send({ type: "audio", on });
  }

  /**
   * Live only: the camera ended the stream (Wi-Fi drop, SDK teardown…). Start it again, a few times a
   * minute at most, so the view recovers by itself. Returns false once the retries are used up.
   */
  reconnect(sn) {
    const now = Date.now();
    this.retries = (this.retries ?? []).filter((t) => now - t < 60_000);
    if (this.retries.length >= 5) return false;
    this.retries.push(now);
    const ws = this.ws;
    this.onStatus("stream dropped · reconnecting…");
    clearTimeout(this.retryTimer);
    const hadSound = !!this.audioCtx;
    this.retryTimer = setTimeout(() => {
      if (this.ws !== ws) return;
      this.start(sn, { keepRetries: true });
      if (hadSound) this.setMuted(false);
    }, 800);
    return true;
  }

  /** Playback only: hold the picture (the server stops releasing frames) and carry on later. */
  pause() {
    if (!this.playback || this.paused) return;
    this.paused = true;
    this.send({ type: "pause" });
    this.audioCtx?.suspend();
    this.updateStatus();
  }

  resume() {
    if (!this.playback || !this.paused) return;
    this.paused = false;
    this.base = null; // arrival vs. recorded clock restarts after the pause
    this.lateness = [];
    this.send({ type: "resume" });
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
    if (!this.queue.length || this.base === null) return;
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
    if (this.audioCtx) return;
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
let sound = true; // shared by live and playback; on by default

function renderSound() {
  const b = $("#player-sound");
  b.classList.toggle("muted-on", !sound);
  b.title = sound ? "Mute (M)" : "Unmute (M)";
}

/** Apply the sound setting to whatever is playing. */
function toggleSound() {
  if (playerTab === "playback") return pb.toggleSound();
  sound = !sound;
  renderSound();
  if (mode === "low-latency") frames.setMuted(!sound);
  else $("#player-video").muted = !sound;
}

function openPlayer(sn, { tab = "live", event = null } = {}) {
  const d = devicesBySn.get(sn);
  zoom.reset();
  currentSn = sn;
  $("#player-title").textContent = d?.name ?? sn;
  $("#player").hidden = false;
  $("#player-mode").value = mode;
  $("#player-mode").disabled = !lowLatencySupported;
  renderSound();
  if (tab === "playback") {
    // Straight to the recordings (also how a camera that's off opens: they're on the HomeBase).
    pb.open(sn);
    pb.pendingEvent = event; // {day, id}: open on that day and play that event
    ptz.open(sn, d);
    nightVision.open(sn, d);
    setTab("playback");
    return;
  }
  startCurrent();
  pb.open(sn);
  ptz.open(sn, d);
  nightVision.open(sn, d);
}

/** Live failed because the camera is switched off: show its recordings instead. */
function liveErrorFallback(msg) {
  if (msg?.name !== "CameraDisabledError" || playerTab !== "live" || !currentSn) return false;
  setTab("playback");
  pb.msg("This camera is switched off, so there's no live view. Showing its recordings.");
  return true;
}

function startCurrent() {
  mse.stop();
  frames?.stop();
  const ll = mode === "low-latency";
  $("#player-video").hidden = ll;
  $("#player-canvas").hidden = !ll;
  $("#player-sound").disabled = false;
  if (ll) {
    frames.start(currentSn);
    if (sound) frames.setMuted(false);
  } else {
    $("#player-video").muted = !sound;
    mse.start(currentSn);
  }
}

function closePlayer() {
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
  zoom.reset();
  mse.stop();
  frames?.stop();
  currentSn = null;
  $("#player").hidden = true;
  ptz.close();
  pb.close();
  nightVision.close();
}

$("#player-mode").addEventListener("change", (e) => {
  zoom.reset();
  mode = e.target.value;
  try {
    localStorage.setItem("eufy-fix.mode", mode);
  } catch {}
  startCurrent();
});

$("#player-close").addEventListener("click", closePlayer);
$("#player").addEventListener("click", (e) => {
  if (e.target === $("#player")) closePlayer();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !$("#player").hidden) closePlayer();
});
$("#player-sound").addEventListener("click", toggleSound);
document.addEventListener("keydown", (e) => {
  if ($("#player").hidden || playerTab !== "live" || e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
  if (e.target.closest?.("input, select, textarea")) return;
  if (e.key.toLowerCase() === "m") toggleSound();
});

// ------------------------------------------------------------------------------------------
// Night vision (Live): the camera's own setting, written through the SDK's nightVision property
// ------------------------------------------------------------------------------------------

const NV_LABELS = { 0: "Off", 1: "Infrared", 2: "Spotlight", 3: "Infrared (always on)" }; // the eufy app's names

const nightVision = {
  sn: null,
  current: null,

  /** Find the nightVision entry in a describe() result, wherever it sits. */
  findSpec(node, depth = 0) {
    if (!node || typeof node !== "object" || depth > 6) return null;
    if (node.property === "nightVision" || node.accessor === "nightVision") return node;
    for (const v of Object.values(node)) {
      const hit = this.findSpec(v, depth + 1);
      if (hit) return hit;
    }
    return null;
  },

  async open(sn, d) {
    this.sn = sn;
    this.current = null;
    const wrap = $("#player-nv-wrap");
    const sel = $("#player-nv");
    wrap.hidden = true;
    const v = d?.properties?.nightVision;
    if (typeof v !== "number") return;
    let values = [0, 1, 2];
    let labels = {};
    try {
      const spec = this.findSpec((await api(`/api/devices/${encodeURIComponent(sn)}/describe`)).describe);
      if (spec?.writable === false) return;
      if (Array.isArray(spec?.values) && spec.values.length) values = spec.values.map(Number);
      labels = spec?.labels ?? {};
    } catch {}
    if (sn !== this.sn) return;
    if (!values.includes(v)) values.push(v);
    // In the eufy app's order: Infrared, Spotlight, Off
    values.sort((a, b) => [1, 3, 2, 0].indexOf(a) - [1, 3, 2, 0].indexOf(b));
    sel.replaceChildren(
      ...values.map((x) => {
        const o = document.createElement("option");
        o.value = String(x);
        o.textContent = NV_LABELS[x] ?? labels[x] ?? `Mode ${x}`;
        return o;
      }),
    );
    sel.value = String(v);
    this.current = v;
    wrap.hidden = playerTab !== "live";
  },

  close() {
    this.sn = null;
    $("#player-nv-wrap").hidden = true;
  },

  async set(value) {
    const sn = this.sn;
    const sel = $("#player-nv");
    const prev = this.current;
    sel.disabled = true;
    try {
      await api(`/api/devices/${encodeURIComponent(sn)}/control`, { property: "nightVision", value });
      this.current = value;
      const d = devicesBySn.get(sn);
      if (d?.properties) d.properties.nightVision = value;
      if (sn === currentSn) $("#player-status").textContent = `Night vision: ${NV_LABELS[value] ?? value}`;
    } catch (e) {
      if (sn === this.sn) sel.value = String(prev);
      if (sn === currentSn) $("#player-status").textContent = `Couldn't change night vision: ${e.message}`;
    } finally {
      sel.disabled = false;
    }
  },
};

$("#player-nv").addEventListener("change", (e) => nightVision.set(Number(e.target.value)));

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
        label(home, "home", "");
        home.title = "Make this the home position";
        home.addEventListener("click", () => this.setHome(p));
        bar.append(home);
      }
      const del = document.createElement("button");
      del.className = "ghost";
      label(del, "trash", "");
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
      label(btn, "trash", "Delete?");
      setTimeout(() => {
        if (this.armedDelete === p.id) {
          this.armedDelete = null;
          label(btn, "trash", "");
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
    // From the layout box and the zoom's own numbers, not getBoundingClientRect(): mid-way through a
    // zoom animation the DOM still reports the old box, and the bullseye would lag behind the picture.
    const z = zoom.z > 1.001 ? zoom.z : 1;
    const r = {
      left: el.offsetLeft + (z > 1 ? zoom.tx : 0), // transform-origin 0 0: x' = tx + z·x
      top: el.offsetTop + (z > 1 ? zoom.ty : 0),
      width: el.offsetWidth * z,
      height: el.offsetHeight * z,
    };
    const scale = Math.min(r.width / iw, r.height / ih); // object-fit: contain
    const w = iw * scale;
    const h = ih * scale;
    const left = r.left + (r.width - w) / 2;
    const top = r.top + (r.height - h) / 2;
    return view === "both" ? { left, top, width: w, height: h / 2 } : { left, top, width: w, height: h };
  },

  /** `animate`: glide with the picture's zoom animation (same timing), so it stays pinned to the scene. */
  update(animate = false) {
    const el = $("#aim");
    el.style.transition = animate ? "left 110ms ease-out, top 110ms ease-out" : "none";
    // Only with both lenses on screen: you aim on the wide view and watch the PTZ view move under it.
    const both = $("#player-view").value === "both";
    const rect = both && ptz.aimOk && ptz.sn && playerTab === "live" ? this.wideRect() : null;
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

// ------------------------------------------------------------------------------------------
// Digital zoom on the picture: scroll to zoom around the pointer, drag to pan, double-click (or 0) to reset.
// Works on live and playback alike; the bullseye keeps aiming correctly because it reads the zoomed box.
// ------------------------------------------------------------------------------------------

const zoom = {
  z: 1,
  tx: 0,
  ty: 0,
  drag: null,
  suppressClick: false,
  MAX: 8,

  media() {
    return [$("#player-canvas"), $("#player-video"), $("#pb-video")];
  },

  visible() {
    return this.media().find((el) => !el.hidden) ?? null;
  },

  apply(animate = false) {
    const el = this.visible();
    if (el) {
      const w = el.offsetWidth;
      const h = el.offsetHeight;
      this.tx = Math.min(0, Math.max(w - w * this.z, this.tx));
      this.ty = Math.min(0, Math.max(h - h * this.z, this.ty));
    }
    const t = this.z > 1.001 ? `translate(${this.tx}px, ${this.ty}px) scale(${this.z})` : "";
    for (const m of this.media()) {
      m.style.transition = animate ? "transform 110ms ease-out" : "none";
      m.style.transform = t;
    }
    const on = this.z > 1.001;
    $("#stage").classList.toggle("zoomed", on);
    $("#zoom-badge").hidden = !on;
    if (on) $("#zoom-level").textContent = `${this.z.toFixed(1)}×`;
    aim.update(animate);
  },

  /** Zoom to `nz`, keeping the point under (clientX, clientY) where it is. */
  zoomAt(clientX, clientY, nz, animate) {
    const el = this.visible();
    if (!el) return;
    nz = Math.min(this.MAX, Math.max(1, nz));
    const s = $("#stage").getBoundingClientRect();
    const ox = clientX - s.left - el.offsetLeft;
    const oy = clientY - s.top - el.offsetTop;
    this.tx = ox - (ox - this.tx) * (nz / this.z);
    this.ty = oy - (oy - this.ty) * (nz / this.z);
    this.z = nz;
    if (nz <= 1.001) this.tx = this.ty = 0;
    this.apply(animate);
  },

  reset(animate = false) {
    this.z = 1;
    this.tx = this.ty = 0;
    this.drag = null;
    this.apply(animate);
  },
};

const stageEl = $("#stage");
stageEl.addEventListener(
  "wheel",
  (e) => {
    if (!zoom.visible()) return;
    e.preventDefault();
    const px = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 400 : 1;
    const k = e.ctrlKey ? 0.01 : 0.0025; // trackpad pinch arrives as ctrl+wheel
    zoom.zoomAt(e.clientX, e.clientY, zoom.z * Math.exp(-e.deltaY * px * k), Math.abs(e.deltaY * px) >= 50);
  },
  { passive: false },
);
stageEl.addEventListener("pointerdown", (e) => {
  if (zoom.z <= 1.001 || e.button !== 0 || e.target === $("#aim") || e.target.closest("#zoom-badge")) return;
  zoom.drag = { x: e.clientX, y: e.clientY, tx: zoom.tx, ty: zoom.ty, moved: false };
  stageEl.setPointerCapture(e.pointerId);
});
stageEl.addEventListener("pointermove", (e) => {
  const d = zoom.drag;
  if (!d) return;
  if (!d.moved && Math.hypot(e.clientX - d.x, e.clientY - d.y) < 4) return;
  d.moved = true;
  stageEl.classList.add("panning");
  zoom.tx = d.tx + (e.clientX - d.x);
  zoom.ty = d.ty + (e.clientY - d.y);
  zoom.apply(false);
});
const endPan = () => {
  if (!zoom.drag) return;
  zoom.suppressClick = zoom.drag.moved; // a pan isn't a click (don't aim the PTZ)
  zoom.drag = null;
  stageEl.classList.remove("panning");
};
stageEl.addEventListener("pointerup", endPan);
stageEl.addEventListener("pointercancel", endPan);
stageEl.addEventListener(
  "click",
  (e) => {
    if (!zoom.suppressClick) return;
    zoom.suppressClick = false;
    e.stopImmediatePropagation();
  },
  true,
);
stageEl.addEventListener("dblclick", (e) => {
  if (e.target === $("#aim") || e.target.closest("#zoom-badge")) return;
  if (zoom.z > 1.001) zoom.reset(true);
  else if (playerTab === "playback") zoom.zoomAt(e.clientX, e.clientY, 2.5, true);
});
$("#zoom-reset").addEventListener("click", (e) => {
  e.stopPropagation();
  zoom.reset(true);
});
new ResizeObserver(() => zoom.z > 1.001 && zoom.apply(false)).observe(stageEl);
document.addEventListener("keydown", (e) => {
  if ($("#player").hidden || e.target.closest?.("input, select, textarea")) return;
  if (e.key === "0" && zoom.z > 1.001) zoom.reset(true);
});

// Fullscreen the stage (not just the video) so the bullseye comes along.
// Fullscreen takes the whole player; header and controls float over the picture and show while the
// pointer is near them (or using them), fading out when it moves away.
const playerBox = $(".player-box");
const fsUi = { idleTimer: 0 };

// Keep the whole player inside the window: the picture gets whatever height the header and the visible
// controls leave (the controls change height with the tab, wrapping, presets…).
function fitStage() {
  let used = 32; // overlay padding
  for (const el of playerBox.children) if (el.id !== "stage" && !el.hidden) used += el.getBoundingClientRect().height;
  // Floor it: fractional heights rounding up by a hair would overflow the window and show a scrollbar.
  playerBox.style.setProperty("--stage-max", `${Math.max(140, Math.floor(window.innerHeight - used) - 1)}px`);
}
const fitObserver = new ResizeObserver(() => fitStage());
for (const el of playerBox.children) if (el.id !== "stage") fitObserver.observe(el);
window.addEventListener("resize", fitStage);
function fsReveal(e) {
  fsUi.last = { clientY: e.clientY, target: e.target };
  if (document.fullscreenElement !== playerBox) return;
  const h = window.innerHeight;
  const bottom = [$("#pb"), $("#ptz")].find((el) => !el.hidden);
  const over = (el) => el && !el.hidden && el.contains(e.target);
  const nearBottom = e.clientY > h - Math.max(140, (bottom?.offsetHeight ?? 0) + 40) || over(bottom) || pb.tl?.drag;
  const nearTop = e.clientY < 90 || over($(".player-head"));
  playerBox.classList.toggle("ui-bottom", !!nearBottom);
  playerBox.classList.toggle("ui-top", !!nearTop);
  // Hide the pointer after a moment of stillness over the picture.
  playerBox.classList.remove("idle");
  clearTimeout(fsUi.idleTimer);
  if (!nearBottom && !nearTop) fsUi.idleTimer = setTimeout(() => playerBox.classList.add("idle"), 2000);
}
playerBox.addEventListener("pointermove", fsReveal);
playerBox.addEventListener("pointerdown", fsReveal);
playerBox.addEventListener("pointerleave", () => playerBox.classList.remove("ui-top", "ui-bottom"));
$("#player-full").addEventListener("click", () => {
  if (document.fullscreenElement) document.exitFullscreen();
  else playerBox.requestFullscreen?.();
});
document.addEventListener("fullscreenchange", () => {
  const fs = document.fullscreenElement === playerBox;
  $("#player-full").classList.toggle("fs-on", fs);
  $("#player-full").title = fs ? "Exit fullscreen" : "Fullscreen";
  playerBox.classList.remove("idle");
  playerBox.classList.toggle("ui-bottom", fs); // show the controls briefly on entry
  if (fs) setTimeout(() => (fsUi.last ? fsReveal(fsUi.last) : playerBox.classList.remove("ui-bottom")), 2500);
  setTimeout(() => aim.update(), 50);
});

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
    label(btn, "target", "Click again to calibrate");
    calibrateArmed = setTimeout(() => {
      calibrateArmed = null;
      label(btn, "target", "Calibrate pan/tilt");
    }, 4000);
    return;
  }
  clearTimeout(calibrateArmed);
  calibrateArmed = null;
  btn.disabled = true;
  label(btn, "target", "Calibrating…");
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
    label(btn, "target", "Calibrate pan/tilt");
  }
});
$("#player-view").addEventListener("change", (e) => {
  zoom.reset();
  ptz.setView(e.target.value);
});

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
// Playback: a day on a timeline. 24/7 footage streams from any moment (lib/continuous.mjs); cameras
// without it play their event recordings as clips.
// ------------------------------------------------------------------------------------------

const pad2 = (n) => String(n).padStart(2, "0");
const isoDay = (d) => `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
const dayStartOf = (iso) => new Date(`${iso}T00:00:00`).getTime() / 1000;
/** 12-hour wall clock for an epoch-ms time. */
const clockOf = (ms, seconds = true) => {
  const d = new Date(ms);
  return clock12(d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds(), { seconds });
};
const dateLabel = (iso) => {
  const today = isoDay(new Date());
  const y = new Date();
  y.setDate(y.getDate() - 1);
  if (iso === today) return "Today";
  if (iso === isoDay(y)) return "Yesterday";
  return new Date(`${iso}T12:00:00`).toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" });
};
const PB_SPEEDS = [1, 2, 4, 8, 16];
const EVENT_TYPES = ["person", "vehicle", "pet", "motion"];
const EVENT_LABEL = { person: "Person", vehicle: "Vehicle", pet: "Pet", motion: "Motion" };

const pb = {
  sn: null,
  day: null, // "YYYY-MM-DD" on the timeline
  events: [],
  ranges: [], // 24/7 footage, [startSec, endSec] of the day
  hidden: new Set(), // event types filtered out ("person", "vehicle", "pet", "motion")
  mode: null, // null | "cont" (24/7 stream) | "clip" (event MP4)
  clip: null, // the event playing as a clip, with its dayStart
  speed: 1,
  get sound() {
    return sound;
  },
  set sound(v) {
    sound = v;
    renderSound();
  },
  target: null, // epoch ms a seek is heading to, until its first frame shows
  awaitFlush: false,
  cache: new Map(), // "sn|day" → {events, ranges, at}
  loadSeq: 0,
  loadedAt: 0,
  tl: null,
  raf: 0,
  lastClock: "",
  lastNowAt: 0,
  scrubTimer: 0,
  lastScrubAt: 0,

  init() {
    this.tl = new Timeline($("#pb-tl"), {
      onSeek: (sec, ev) => this.clickAt(sec, ev),
      onScrubEnd: (sec) => this.scrubEnd(sec),
    });
    try {
      const s = Number(localStorage.getItem("eufy-fix.pb-speed"));
      if (PB_SPEEDS.includes(s)) this.speed = s;
    } catch {}
    this.syncButtons();
  },

  open(sn) {
    this.stop();
    this.sn = sn;
    this.events = [];
    this.ranges = [];
    this.day = isoDay(new Date());
    setTab("live");
  },

  close() {
    this.stop();
    this.sn = null;
    cancelAnimationFrame(this.raf);
    this.raf = 0;
  },

  msg(t) {
    $("#pb-msg").textContent = t;
  },

  dayStart() {
    return dayStartOf(this.day);
  },

  isToday() {
    return this.day === isoDay(new Date());
  },

  covered(sec) {
    return this.ranges.some(([a, b]) => sec >= a && sec < b);
  },

  // ---- day + data -----------------------------------------------------------------------

  /** Entering the Playback tab: today, playing from 12 AM (once the day's footage is known). */
  show() {
    const ev = this.pendingEvent;
    this.pendingEvent = null;
    this.day = ev?.day ?? isoDay(new Date());
    this.autoplay = ev ? { id: ev.id } : true;
    this.tl.setView(0, DAY, false);
    this.renderDay();
    this.loadDay();
    if (!this.raf) this.loop();
  },

  /**
   * Start the pending autoplay. Today: the first 24/7 footage from midnight, else the first event. Nothing
   * today (a camera that's off, say): the most recent day with recordings, from its latest event.
   */
  maybeAutoplay({ final = false } = {}) {
    if (!this.autoplay || this.mode || $("#pb").hidden) return;
    if (typeof this.autoplay === "object") {
      // Opened from an event in the home feed: play that one once it's in the list.
      const e = this.events.find((x) => x.id === this.autoplay.id);
      if (!e && !final) return;
      this.autoplay = false;
      if (e) {
        this.tl.setView(Math.max(0, e.startSec - 1800), 3600, false);
        this.playEvent(e);
      } else this.msg("That event isn't on the HomeBase any more.");
      return;
    }
    if (this.autoplay === "latest") {
      if (!final && !this.events.length) return;
      this.autoplay = false;
      if (this.events.length) this.playEvent(this.events.at(-1));
      else if (frames && this.ranges.length) this.seekTo((this.dayStart() + this.ranges.at(-1)[1] - 60) * 1000);
      return;
    }
    if (!this.isToday()) return;
    if (frames && this.ranges.length) {
      this.autoplay = false;
      this.seekTo((this.dayStart() + this.ranges[0][0]) * 1000);
    } else if (final) {
      this.autoplay = false;
      if (this.events.length) this.playClip(this.events[0]);
      else this.findLatestDay();
    }
  },

  /** Look back up to two weeks for the newest day with recordings and open it. */
  async findLatestDay() {
    const sn = this.sn;
    const seq = this.loadSeq;
    for (let i = 1; i <= 14; i++) {
      const d = new Date();
      d.setDate(d.getDate() - i);
      const iso = isoDay(d);
      let r;
      try {
        r = await api(`/api/devices/${sn}/events?date=${iso.replaceAll("-", "")}`);
      } catch {
        continue;
      }
      if (sn !== this.sn || seq !== this.loadSeq || this.mode) return; // the viewer moved on
      if (r.events.length) {
        this.setDay(iso, { autoplay: "latest" });
        this.note = `Nothing recorded today. Showing ${dateLabel(iso)}, the most recent day with recordings.`;
        this.msg(this.note);
        return;
      }
    }
    if (sn === this.sn && seq === this.loadSeq) this.msg("Nothing recorded in the last two weeks.");
  },

  setDay(iso, { autoplay = false } = {}) {
    this.autoplay = autoplay;
    this.note = "";
    if (iso > isoDay(new Date())) return;
    this.day = iso;
    this.renderDay();
    this.tl.setView(0, DAY, false);
    this.loadDay();
  },

  renderDay() {
    const today = this.isToday();
    $("#pb-date-label").textContent = dateLabel(this.day);
    $("#pb-date").value = this.day;
    $("#pb-date").max = isoDay(new Date());
    $("#pb-next-day").disabled = today;
    $("#pb-today").hidden = today;
  },

  /** Load a day's events and 24/7 ranges: instantly from cache, then fresh from the HomeBase. */
  async loadDay({ quiet = false } = {}) {
    const sn = this.sn;
    const day = this.day;
    const seq = ++this.loadSeq;
    const key = `${sn}|${day}`;
    const hit = this.cache.get(key);
    const today = this.isToday();
    const nowSec = today ? Date.now() / 1000 - this.dayStart() : null;
    this.loadedAt = Date.now();
    this.events = hit?.events ?? (quiet ? this.events : []);
    this.ranges = hit?.ranges ?? (quiet ? this.ranges : []);
    this.tl.setData({ events: this.shownEvents(), ranges: this.ranges, now: nowSec, loading: !hit && !quiet });
    this.renderList();
    this.updateCount();
    if (!quiet) this.msg("");
    if (hit) this.maybeAutoplay({ final: !!hit.events.length || !!hit.ranges.length });
    if (hit && (!today || Date.now() - hit.at < 60_000)) return;

    const stale = () => seq !== this.loadSeq || sn !== this.sn || day !== this.day;
    const entry = { events: hit?.events ?? [], ranges: hit?.ranges ?? [], at: Date.now() };
    const from = this.dayStart();
    const to = Math.min(from + DAY, Math.floor(Date.now() / 1000));
    const evP = api(`/api/devices/${sn}/events?date=${day.replaceAll("-", "")}`).then((r) => {
      entry.events = r.events;
      if (stale()) return;
      this.events = r.events;
      this.tl.setData({ events: this.shownEvents() });
      this.renderList();
      this.updateCount();
    });
    const rgP = (to > from ? api(`/api/devices/${sn}/continuous?from=${from}&to=${to}`) : Promise.resolve({ ranges: [] })).then((r) => {
      entry.ranges = r.ranges.map((x) => [Math.max(0, x.start - from), Math.min(DAY, x.end - from)]).filter(([a, b]) => b > a);
      if (stale()) return;
      this.ranges = entry.ranges;
      this.tl.setData({ ranges: this.ranges });
      this.maybeAutoplay();
      this.updateCount();
    });
    const [ev, rg] = await Promise.allSettled([evP, rgP]);
    if (stale()) return;
    this.tl.setData({ loading: false });
    if (ev.status === "fulfilled" || rg.status === "fulfilled") this.cache.set(key, entry);
    if (ev.status === "rejected" && rg.status === "rejected") this.msg(`Couldn't load this day: ${ev.reason?.message ?? ev.reason}`);
    else if (!quiet && !this.events.length && !this.ranges.length) this.msg("Nothing recorded on this day.");
    this.maybeAutoplay({ final: true });
  },

  /** Events shown (type filter applied). An event shows if any of its types is shown. */
  shownEvents() {
    return this.hidden.size ? this.events.filter((e) => (e.types ?? ["motion"]).some((t) => !this.hidden.has(t))) : this.events;
  },

  updateCount() {
    const n = this.events.length;
    const cov = this.ranges.reduce((t, [a, b]) => t + b - a, 0);
    const parts = [];
    if (cov) parts.push(cov >= DAY - 120 ? "24/7 all day" : `24/7 ${cov >= 3600 ? `${(cov / 3600).toFixed(1)} h` : `${Math.max(1, Math.round(cov / 60))} min`}`);
    if (!n) parts.push("no events");
    $("#pb-count").textContent = parts.join(" · ");
    $("#pb-autonext-wrap").hidden = !!this.ranges.length || !n;
    // Legend: one toggle per event type present today, with its count.
    const counts = {};
    for (const e of this.events) for (const t of e.types ?? ["motion"]) counts[t] = (counts[t] ?? 0) + 1;
    const legend = $("#pb-types");
    legend.innerHTML = "";
    for (const t of EVENT_TYPES.filter((t) => counts[t])) {
      const b = document.createElement("button");
      b.className = `pb-type t-${t}${this.hidden.has(t) ? " off" : ""}`;
      b.title = `${this.hidden.has(t) ? "Show" : "Hide"} ${EVENT_LABEL[t].toLowerCase()} events`;
      b.innerHTML = `${icon(t)}<span>${counts[t]}</span>`;
      b.addEventListener("click", () => {
        this.hidden.has(t) ? this.hidden.delete(t) : this.hidden.add(t);
        this.tl.setData({ events: this.shownEvents() });
        this.renderList();
        this.updateCount();
      });
      legend.append(b);
    }
  },

  renderList() {
    const list = $("#pb-list");
    list.innerHTML = "";
    for (const e of [...this.shownEvents()].reverse()) {
      const b = document.createElement("button");
      const types = e.types ?? ["motion"];
      b.className = `pb-chip t-${types[0]}`;
      b.dataset.id = e.id;
      b.title = types.map((t) => EVENT_LABEL[t]).join(" + ");
      b.innerHTML = `${types.map((t) => `<i class="ti t-${t}">${icon(t)}</i>`).join("")}<span>${clock12(e.startSec)}</span><span class="dur">${Math.max(1, e.endSec - e.startSec)}s</span>`;
      b.addEventListener("click", () => this.playEvent(e));
      list.append(b);
    }
    this.markChip(this.currentEventId, true);
  },

  markChip(id, force = false) {
    if (id === this.markedChip && !force) return;
    this.markedChip = id;
    for (const c of document.querySelectorAll("#pb-list .pb-chip.current")) c.classList.remove("current");
    const c = id && document.querySelector(`#pb-list [data-id="${id}"]`);
    if (c) {
      c.classList.add("current");
      c.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  },

  // ---- where we are -----------------------------------------------------------------------

  /** Epoch ms of what's on screen (or where a seek is heading), null when nothing is playing. */
  posMs() {
    if (this.target !== null) return this.target;
    if (this.mode === "cont") return frames.position ?? null;
    if (this.mode === "clip" && this.clip) return (this.clip.dayStart + this.clip.startSec + ($("#pb-video").currentTime || 0)) * 1000;
    return null;
  },

  isPlaying() {
    if (this.mode === "cont") return !frames.paused && !frames.ended && !frames.failed;
    if (this.mode === "clip") return !$("#pb-video").paused;
    return false;
  },

  loop() {
    this.raf = requestAnimationFrame(() => this.loop());
    if ($("#pb").hidden) return;
    const ms = this.posMs();
    const sec = ms === null ? null : ms / 1000 - this.dayStart();
    const inDay = sec !== null && sec >= 0 && sec < DAY;
    const ev = inDay ? this.events.find((e) => sec >= e.startSec - 0.5 && sec <= e.endSec + 0.5) : null;
    this.currentEventId = ev?.id ?? null;
    this.tl.setPlayhead(inDay ? sec : null, this.currentEventId);
    this.markChip(this.currentEventId);

    const time = ms === null ? "—" : clockOf(ms);
    const sub =
      ms === null
        ? this.ranges.length || this.events.length
          ? "Click the timeline to play"
          : ""
        : [
            dateLabel(isoDay(new Date(ms))),
            this.mode === "clip" ? "event clip" : "24/7",
            this.speed !== 1 ? `${this.speed}×` : "",
            this.target !== null ? "loading…" : !this.isPlaying() ? (this.mode === "cont" && frames.ended ? "ended" : "paused") : "",
          ]
            .filter(Boolean)
            .join(" · ");
    const key = time + sub;
    if (key !== this.lastClock) {
      this.lastClock = key;
      $("#pb-time").textContent = time;
      $("#pb-sub").textContent = sub;
      this.syncButtons();
    }
    // Keep "now" and today's coverage current.
    const now = Date.now();
    if (this.isToday() && now - this.lastNowAt > 5000) {
      this.lastNowAt = now;
      this.tl.setData({ now: now / 1000 - this.dayStart() });
      if (now - this.loadedAt > 60_000) this.loadDay({ quiet: true });
    }
  },

  syncButtons() {
    $("#pb-play").classList.toggle("playing", this.isPlaying());
    for (const b of document.querySelectorAll("#pb-speed button")) b.classList.toggle("on", Number(b.dataset.speed) === this.speed);
    const span = this.tl?.span();
    for (const b of document.querySelectorAll("#pb-zoom button")) b.classList.toggle("on", !!span && Math.abs(Number(b.dataset.span) - span) / span < 0.05);
  },

  busy(on) {
    clearTimeout(this.busyTimer);
    $("#stage-busy").hidden = !on;
    if (on) this.busyTimer = setTimeout(() => ($("#stage-busy").hidden = true), 10_000);
  },

  // ---- playing ----------------------------------------------------------------------------

  clickAt(sec, ev) {
    this.autoplay = false;
    const at = ev ? Math.max(0, ev.startSec - 2) : sec;
    if (frames && this.covered(ev ? ev.startSec : sec)) return this.seekTo((this.dayStart() + at) * 1000);
    if (ev) return this.playClip(ev);
    this.msg(this.isToday() && sec > Date.now() / 1000 - this.dayStart() ? "That hasn't happened yet." : `Nothing recorded at ${clock12(sec)}.`);
  },

  playEvent(e) {
    this.autoplay = false;
    if (frames && this.covered(e.startSec)) this.seekTo((this.dayStart() + Math.max(0, e.startSec - 2)) * 1000);
    else this.playClip(e);
  },

  /** Play the 24/7 recording from epoch ms `ms`. `hold`: show that frame and stay paused (scrubbing). */
  seekTo(ms, { hold = false } = {}) {
    ms = Math.min(ms, Date.now() - 4000);
    this.tl?.hold(ms / 1000 - this.dayStart());
    this.msg("");
    this.target = ms;
    this.busy(true);
    const live = this.mode === "cont" && frames.ws?.readyState === WebSocket.OPEN && !frames.ended && !frames.failed;
    if (live) {
      this.awaitFlush = true;
      frames.seek(ms, hold);
    } else this.startCont(ms, hold);
  },

  startCont(ms, hold) {
    this.stopClip();
    this.mode = "cont";
    $("#pb-video").hidden = true;
    $("#player-canvas").hidden = false;
    this.awaitFlush = false;
    frames.onFlush = () => (this.awaitFlush = false);
    frames.onPosition = () => {
      if (this.awaitFlush || this.target === null) return;
      this.target = null;
      this.busy(false);
    };
    frames.onEnded = () => this.msg("Reached the end of the recording.");
    frames.start(this.sn, { playback: { t: ms / 1000, speed: this.speed, audio: this.sound } });
    if (this.sound) frames.setMuted(false);
    if (hold) frames.seek(ms, true);
  },

  scrub(sec) {
    this.autoplay = false;
    const ms = (this.dayStart() + sec) * 1000;
    clearTimeout(this.scrubTimer);
    if (this.mode === "clip" && this.clip && this.clip.dayStart === this.dayStart() && sec >= this.clip.startSec && sec <= this.clip.endSec) {
      $("#pb-video").currentTime = sec - this.clip.startSec;
      return;
    }
    if (!frames || !this.covered(sec)) return;
    // Previews at most every ~120 ms, plus one for where the drag stops.
    const wait = 120 - (performance.now() - this.lastScrubAt);
    if (wait > 0) {
      this.scrubTimer = setTimeout(() => this.scrub(sec), wait);
      return;
    }
    this.lastScrubAt = performance.now();
    this.seekTo(ms, { hold: true });
  },

  scrubEnd(sec) {
    clearTimeout(this.scrubTimer);
    if (sec === null) return;
    if (this.mode === "clip" && this.clip && this.clip.dayStart === this.dayStart() && sec >= this.clip.startSec && sec <= this.clip.endSec) return;
    if (frames && this.covered(sec)) return this.seekTo((this.dayStart() + sec) * 1000);
    const ev = this.events.find((e) => sec >= e.startSec && sec <= e.endSec);
    if (ev) return this.playClip(ev);
    // Stopped in a gap: the next recording after it (24/7 or an event), else the last one before it.
    const nextRange = frames ? this.ranges.find(([a]) => a > sec)?.[0] : undefined;
    const nextEv = this.events.find((e) => e.startSec > sec);
    if (nextRange !== undefined && (!nextEv || nextRange <= nextEv.startSec)) return this.seekTo((this.dayStart() + nextRange) * 1000);
    if (nextEv) return this.playEvent(nextEv);
    const last = frames ? this.ranges[this.ranges.length - 1] : null;
    if (last) return this.seekTo((this.dayStart() + Math.max(last[0], last[1] - 10)) * 1000);
    if (this.events.length) return this.playEvent(this.events[this.events.length - 1]);
    this.msg(`Nothing recorded at ${clock12(sec)}.`);
  },

  playClip(e) {
    this.tl?.hold(e.startSec);
    this.stopCont();
    this.mode = "clip";
    this.clip = { ...e, dayStart: this.dayStart() };
    this.target = null;
    const v = $("#pb-video");
    $("#player-canvas").hidden = true;
    v.hidden = false;
    this.busy(true);
    this.msg(e.cached ? "" : `Fetching the ${clock12(e.startSec)} recording from the HomeBase…`);
    v.src = `/api/devices/${this.sn}/events/${e.id}/video`;
    v.muted = !this.sound;
    v.playbackRate = this.speed;
    v.play().catch((err) => {
      if (err?.name === "NotAllowedError" && !v.muted) {
        this.sound = false;
        v.muted = true;
        v.play().catch(() => {});
      }
    });
    this.prefetchNext();
  },

  nextEvent() {
    if (!this.clip) return null;
    const i = this.events.findIndex((e) => e.id === this.clip.id);
    return i >= 0 ? (this.events[i + 1] ?? null) : null;
  },

  // Fetch the next clip now so auto-play doesn't wait on the HomeBase.
  prefetchNext() {
    const n = this.nextEvent();
    if (!n || n.cached || !$("#pb-autonext").checked || this.ranges.length) return;
    fetch(`/api/devices/${this.sn}/events/${n.id}/video`, { headers: { range: "bytes=0-0" } })
      .then((r) => {
        r.body?.cancel();
        if (r.ok) n.cached = true;
      })
      .catch(() => {});
  },

  // ---- transport --------------------------------------------------------------------------

  togglePlay() {
    this.autoplay = false;
    if (this.mode === "cont") {
      if (frames.ended || frames.failed || frames.ws?.readyState !== WebSocket.OPEN) {
        const ms = this.posMs();
        if (ms !== null) this.seekTo(ms);
      } else if (frames.paused) frames.resume();
      else frames.pause();
    } else if (this.mode === "clip") {
      const v = $("#pb-video");
      v.paused ? v.play().catch(() => {}) : v.pause();
    } else {
      // Nothing playing yet: start a minute before now (today) or at the day's first footage.
      const nowSec = Date.now() / 1000 - this.dayStart();
      if (this.ranges.length) {
        const last = this.ranges.at(-1);
        const sec = this.isToday() ? Math.max(last[0], Math.min(last[1], nowSec) - 60) : this.ranges[0][0];
        this.seekTo((this.dayStart() + sec) * 1000);
      } else if (this.events.length) this.playClip(this.isToday() ? this.events.at(-1) : this.events[0]);
    }
    this.lastClock = "";
  },

  skip(delta) {
    const ms = this.posMs();
    if (ms === null) return;
    if (this.mode === "clip") {
      const v = $("#pb-video");
      const t = v.currentTime + delta;
      if (t >= 0 && t <= (v.duration || 0)) return void (v.currentTime = t);
    }
    const sec = (ms + delta * 1000) / 1000 - this.dayStart();
    if (frames && this.covered(sec)) this.seekTo(ms + delta * 1000);
  },

  setSpeed(v) {
    if (!PB_SPEEDS.includes(v)) return;
    this.speed = v;
    try {
      localStorage.setItem("eufy-fix.pb-speed", String(v));
    } catch {}
    if (this.mode === "cont") frames.setSpeed(v);
    if (this.mode === "clip") $("#pb-video").playbackRate = v;
    this.lastClock = "";
    this.syncButtons();
  },

  toggleSound() {
    this.sound = !this.sound;
    if (this.mode === "cont") frames.setAudio(this.sound);
    if (this.mode === "clip") $("#pb-video").muted = !this.sound;
    if (this.sound && this.speed !== 1) this.msg("Sound plays at 1× only.");
    this.syncButtons();
  },

  // ---- stopping ---------------------------------------------------------------------------

  stopCont() {
    if (this.mode !== "cont") return;
    frames.onPosition = frames.onEnded = frames.onFlush = null;
    frames.stop();
    $("#player-canvas").hidden = true;
    this.mode = null;
  },

  stopClip() {
    const v = $("#pb-video");
    v.pause();
    v.removeAttribute("src");
    v.load();
    if (this.mode === "clip") this.mode = null;
    this.clip = null;
  },

  stop() {
    this.autoplay = false;
    this.stopCont();
    this.stopClip();
    this.target = null;
    this.busy(false);
    this.lastClock = "";
  },
};

function setTab(tab) {
  playerTab = tab;
  zoom.reset();
  for (const b of document.querySelectorAll("#player-tabs button")) b.classList.toggle("on", b.dataset.tab === tab);
  const live = tab === "live";
  $("#pb").hidden = live;
  $("#pb-video").hidden = live || pb.mode === "cont";
  $("#player-mode").hidden = !live;
  $("#player-status").hidden = !live;
  $("#player-nv-wrap").hidden = !live || nightVision.current == null || !nightVision.sn;
  $("#ptz").hidden = !live || !ptz.has;
  if (live) {
    pb.stop();
    $("#pb-video").hidden = true;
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

pb.init();
$("#pb-play").addEventListener("click", () => pb.togglePlay());
$("#pb-back").addEventListener("click", (e) => pb.skip(e.shiftKey ? -60 : -10));
$("#pb-fwd").addEventListener("click", (e) => pb.skip(e.shiftKey ? 60 : 10));
for (const b of document.querySelectorAll("#pb-speed button")) b.addEventListener("click", () => pb.setSpeed(Number(b.dataset.speed)));
for (const b of document.querySelectorAll("#pb-zoom button")) {
  b.addEventListener("click", () => {
    pb.tl.zoomTo(Number(b.dataset.span));
    setTimeout(() => pb.syncButtons(), 0);
  });
}
$("#pb-tl").addEventListener("wheel", () => setTimeout(() => pb.syncButtons(), 0), { passive: true });
// Buttons shouldn't keep focus (Space would press them again instead of play/pause).
for (const b of document.querySelectorAll("#pb button")) b.addEventListener("pointerup", () => b.blur());

const shiftDay = (delta) => {
  const d = new Date(`${pb.day}T12:00:00`);
  d.setDate(d.getDate() + delta);
  pb.setDay(isoDay(d));
};
$("#pb-prev-day").addEventListener("click", () => shiftDay(-1));
$("#pb-next-day").addEventListener("click", () => shiftDay(1));
$("#pb-today").addEventListener("click", () => pb.setDay(isoDay(new Date())));
$("#pb-date-btn").addEventListener("click", () => {
  try {
    $("#pb-date").showPicker();
  } catch {
    $("#pb-date").focus();
  }
});
$("#pb-date").addEventListener("change", (e) => e.target.value && pb.setDay(e.target.value));

document.addEventListener("keydown", (e) => {
  if ($("#player").hidden || playerTab !== "playback" || e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.target.closest?.("input, select, textarea")) return;
  const i = PB_SPEEDS.indexOf(pb.speed);
  if (e.key === " ") pb.togglePlay();
  else if (e.key === "ArrowLeft") pb.skip(e.shiftKey ? -60 : -10);
  else if (e.key === "ArrowRight") pb.skip(e.shiftKey ? 60 : 10);
  else if (e.key === "[") pb.setSpeed(PB_SPEEDS[Math.max(0, i - 1)]);
  else if (e.key === "]") pb.setSpeed(PB_SPEEDS[Math.min(PB_SPEEDS.length - 1, i + 1)]);
  else if (e.key.toLowerCase() === "m") pb.toggleSound();
  else return;
  e.preventDefault();
});

const pbVideo = $("#pb-video");
pbVideo.addEventListener("playing", () => {
  pb.busy(false);
  if (pb.clip && !pb.clip.cached) {
    pb.clip.cached = true;
    const e = pb.events.find((x) => x.id === pb.clip.id);
    if (e) e.cached = true;
  }
  if (pb.mode === "clip") pb.msg(pb.note ?? "");
});
pbVideo.addEventListener("waiting", () => pb.mode === "clip" && pb.busy(true));
pbVideo.addEventListener("seeked", () => pb.busy(false));
pbVideo.addEventListener("ended", () => {
  const n = pb.nextEvent();
  if (n && $("#pb-autonext").checked) pb.playClip(n);
});
pbVideo.addEventListener("error", () => {
  if (pb.clip && pbVideo.getAttribute("src")) {
    pb.busy(false);
    pb.msg(`Couldn't play the ${clock12(pb.clip.startSec)} recording (the HomeBase may have deleted it).`);
  }
});

// ------------------------------------------------------------------------------------------

renderAuth(await api("/api/auth"));
connectEvents();
