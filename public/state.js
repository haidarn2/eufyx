// eufyX web — the device list, card pictures and what each camera records, shared by every page.

import { api, enc, prefs } from "./util.js";

export const WIRED_MODELS = new Set(["T8172", "T8600"]); // mains powered: their battery reading means nothing

export const store = {
  devices: [],
  bySn: new Map(),
  loaded: false,
  loading: false,
  error: null,
  /** sn → {url, at, dual} : the card picture (latest event picture, or a fresh snapshot). */
  pictures: new Map(),
  noPicture: new Set(),
  /** sn → true while a power switch is under way (the state being asked for). */
  powerPending: new Map(),
  /** sn → true/false while a motion-detection switch is under way (the state being asked for). */
  motionPending: new Map(),
  auth: null,
  pushUp: null,
};

const listeners = new Set();
/** Call `fn(kind)` when something changes ("devices" | "picture" | "power" | "push"). Returns an unsubscribe. */
export function subscribe(fn) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}
export function notify(kind, detail) {
  for (const fn of listeners) {
    try {
      fn(kind, detail);
    } catch (e) {
      console.error(e);
    }
  }
}

export const isCamera = (d) => !!(d && (d.canLive || d.canSnapshot));
export const isHomeBase = (d) => d?.deviceClass === "homebase";
export const isLock = (d) => !!d?.capabilities?.includes("lock");
export const hasPtz = (d) => !!d?.capabilities?.includes("ptz");
export const isWired = (d) => WIRED_MODELS.has(String(d?.model ?? "").toUpperCase().slice(0, 5));

/** "offline" (no link to the HomeBase: no Wi-Fi at all), "off" (switched off in eufy), or "on". */
export function camState(d) {
  const p = d?.properties ?? {};
  if (typeof p.wifiRssi === "number" && p.wifiRssi <= -100) return "offline";
  return p.enabled === false ? "off" : "on";
}

/**
 * The card's on/off switch is offered: the camera says so ("power"), or it's a HomeBase camera of a kind eufy's own
 * app switches (the Android app's rule: attached to a station, not a T84xx standalone indoor camera).
 */
export function canSwitchPower(d) {
  if (!isCamera(d)) return false;
  if (d.capabilities?.includes("power")) return true;
  return !!d.stationSn && d.stationSn !== d.sn && !/^T84/i.test(d.model ?? "");
}

// ---- 24/7 recording ------------------------------------------------------------------------------------

const learned = prefs.get("continuous", {}); // sn → {has, at}

/** The camera records 24/7: its own setting when it reports one, else what a look at the HomeBase found. */
export function recordsContinuously(sn) {
  const d = store.bySn.get(sn);
  const v = d?.properties?.continuousRecording;
  if (typeof v === "boolean") return v;
  return learned[sn]?.has ?? false;
}

/** Seen by a player: this camera has (or lacks) 24/7 footage. */
export function learnContinuous(sn, has) {
  learned[sn] = { has, at: Date.now() };
  prefs.set("continuous", learned);
}

let probing = false;
/** For cameras that don't report the setting: ask the HomeBase for the last two days' 24/7 ranges (read-only), at most once a day. */
async function probeContinuous() {
  if (probing) return;
  probing = true;
  try {
    await new Promise((r) => setTimeout(r, 8000));
    for (const d of store.devices.filter(isCamera)) {
      if (typeof d.properties?.continuousRecording === "boolean") continue;
      if (learned[d.sn] && Date.now() - learned[d.sn].at < 20 * 3600_000) continue;
      if (document.querySelector(".pl")) continue; // a player is open: it uses the HomeBase
      const now = Math.floor(Date.now() / 1000);
      try {
        const r = await api(`/api/devices/${enc(d.sn)}/continuous?from=${now - 2 * 86400}&to=${now}`);
        learnContinuous(d.sn, r.ranges.length > 0);
        notify("devices");
      } catch {}
    }
  } finally {
    probing = false;
  }
}

// ---- loading -------------------------------------------------------------------------------------------

let loadJob = null;
/** `fresh`: past the server's minute-old list (the user's refresh, or reading back a change). The poll uses the cache. */
export function loadDevices({ pictures = true, fresh = false } = {}) {
  if (loadJob) return loadJob;
  store.loading = true;
  notify("devices");
  loadJob = (async () => {
    try {
      const devices = await api(`/api/devices${fresh ? "?fresh=1" : ""}`);
      devices.sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
      store.devices = devices;
      store.bySn = new Map(devices.map((d) => [d.sn, d]));
      store.error = null;
      store.loaded = true;
      if (pictures) for (const d of devices.filter(isCamera)) if (!store.pictures.has(d.sn)) loadThumb(d.sn);
      probeContinuous();
    } catch (e) {
      store.error = e.message;
    } finally {
      store.loading = false;
      loadJob = null;
      notify("devices");
    }
  })();
  return loadJob;
}

const thumbJobs = new Map();
/** The card picture: the latest event picture (or a push thumbnail); `live`: a fresh snapshot (wakes the camera). */
export function loadThumb(sn, { live = false } = {}) {
  const key = `${sn}|${live}`;
  if (thumbJobs.has(key)) return thumbJobs.get(key);
  const job = (async () => {
    try {
      let res = await fetch(`/api/devices/${enc(sn)}/${live ? "snapshot?live=1" : "thumb"}`);
      if (!res.ok && !live) res = await fetch(`/api/devices/${enc(sn)}/snapshot`);
      if (!res.ok) {
        const { error } = await res.json().catch(() => ({}));
        if (!store.pictures.has(sn)) store.noPicture.add(sn);
        notify("picture", sn);
        if (live) throw new Error(error || "Couldn't take a snapshot");
        return;
      }
      const at = res.headers.get("x-event-time");
      const blob = await res.blob();
      const url = URL.createObjectURL(blob);
      const img = new Image();
      await new Promise((ok) => {
        img.onload = img.onerror = ok;
        img.src = url;
      });
      const prev = store.pictures.get(sn);
      // A dual-lens camera's picture is both lenses stacked: pages show the wide (top) one.
      store.pictures.set(sn, { url, at: live ? null : at, dual: img.naturalHeight > img.naturalWidth * 0.9, fresh: live });
      store.noPicture.delete(sn);
      if (prev) setTimeout(() => URL.revokeObjectURL(prev.url), 5000);
      notify("picture", sn);
    } catch (e) {
      if (live) throw e;
      if (!store.pictures.has(sn)) {
        store.noPicture.add(sn);
        notify("picture", sn);
      }
    } finally {
      thumbJobs.delete(key);
    }
  })();
  thumbJobs.set(key, job);
  return job;
}

/** Switch a camera on or off (the user's own click on the card's switch). */
export async function setPower(sn, on) {
  store.powerPending.set(sn, on);
  notify("power", sn);
  try {
    await api(`/api/devices/${enc(sn)}/power`, { on });
    const d = store.bySn.get(sn);
    if (d?.properties) d.properties.enabled = on;
  } finally {
    store.powerPending.delete(sn);
    notify("power", sn);
    notify("devices");
  }
  // The cloud's copy follows a little later; read it again then.
  setTimeout(() => loadDevices({ pictures: false, fresh: true }), 6000);
}

/**
 * Turn a camera's motion detection on or off (the card's walking-figure button): shown at once, put back if the
 * HomeBase refuses. Notifies "motion" for the card.
 */
export async function setMotion(sn, on) {
  store.motionPending.set(sn, on); // what the card shows meanwhile
  notify("motion", sn);
  try {
    await api(`/api/devices/${enc(sn)}/settings`, { key: "motionDetection", value: on ? 1 : 0 });
    const d = store.bySn.get(sn);
    if (d) d.motion = on;
  } finally {
    store.motionPending.delete(sn);
    notify("motion", sn);
  }
}

/** The order the user arranged a group in (by dragging), then the given fallback order. */
export function arranged(list, key, fallback) {
  const order = prefs.get(key, []);
  return [...list].sort((a, b) => {
    const ia = order.indexOf(a.sn);
    const ib = order.indexOf(b.sn);
    if (ia !== ib) return (ia < 0 ? Infinity : ia) - (ib < 0 ? Infinity : ib);
    return fallback(a, b);
  });
}

export const byName = (a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" });
/** Other devices: HomeBases first, then locks, then the rest, by name. */
export function othersOrder(a, b) {
  const rank = (d) => (isHomeBase(d) ? 0 : isLock(d) ? 1 : 2);
  return rank(a) - rank(b) || byName(a, b);
}

export function cameras() {
  return arranged(store.devices.filter(isCamera), "order.cameras", byName);
}
export function otherDevices() {
  return arranged(store.devices.filter((d) => !isCamera(d)), "order.others", othersOrder);
}

/** The HomeBase a device records to. */
export function stationOf(d) {
  if (!d?.stationSn || d.stationSn === d.sn) return null;
  return store.bySn.get(d.stationSn) ?? null;
}

/**
 * How the eufyX server reaches the HomeBase, as far as the page can tell: "local" when the HomeBase reports an
 * address on a private network (the server runs on the same LAN), "remote" otherwise; null when it's offline.
 */
export function routeOf(d) {
  const st = isHomeBase(d) ? d : stationOf(d);
  if (!st) return null;
  if (st.properties?.hubStatus === false) return null;
  const ip = String(st.properties?.ipAddress ?? "");
  if (!ip) return null;
  return /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|169\.254\.)/.test(ip) ? "local" : "remote";
}
