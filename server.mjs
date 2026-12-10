// eufyx (eufy-fix) — a small self-hosted server that talks to eufy through @mega-yfue/eufy-sdk and serves
// a web UI. The browser never talks to eufy directly: this process holds the session, keeps the
// HomeBase P2P connection warm, and relays live video as fragmented MP4 over a WebSocket.

import http from "node:http";
import path from "node:path";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { readFileSync, writeFileSync, existsSync, statSync, createReadStream } from "node:fs";
import { pipeline } from "node:stream";
import { inspect } from "node:util";
import { WebSocketServer } from "ws";
import {
  EufyMega,
  FileSessionStore,
  LoginStatus,
  ConsoleLogger,
  StoredSnapshotUnavailableError,
  buildDeviceNameBody,
} from "@mega-yfue/eufy-sdk";
import { codecsFromInit, allowInBandParameterSets } from "./lib/mp4-codecs.mjs";
import { videoOnlyInit, videoOnlyFragment } from "./lib/fmp4-video-only.mjs";
import { Playback } from "./lib/playback.mjs";
import { streamContinuous, continuousRanges } from "./lib/continuous.mjs";
import { streamUnderWay } from "./lib/underway.mjs";
import { countryFromIp } from "./lib/geo.mjs";
import { updateInfo } from "./lib/updates.mjs";
import { installLensHook, applyLens, lensOf, isLensCamera, LENSES } from "./lib/lens.mjs";
import { readZones, zoneLimits, zonePlan } from "./lib/zones.mjs";
import { StationTables, STATION_TABLE_QUERY, CAMERA_INFO } from "./lib/station-table.mjs";

const ROOT = import.meta.dirname;
const PUBLIC = path.join(ROOT, "public");
const SESSION_FILE = path.join(ROOT, ".eufy-session.json");
const ACCOUNT_FILE = path.join(ROOT, ".eufy-account.json"); // just the email, for display after a restart
const PTZ_STATE_FILE = path.join(ROOT, ".eufy-ptz-state.json"); // last tracking/linkage values set from here
const HOST = process.env.HOST || "127.0.0.1";
const PORT = Number(process.env.PORT || 8080);
/** A serial for a log line: its model prefix and last two characters (and nothing a request could smuggle in). */
const maskSn = (sn) => {
  const s = String(sn ?? "").replace(/[^0-9A-Za-z]/g, "");
  return s.length > 7 ? `${s.slice(0, 5)}…${s.slice(-2)}` : "…";
};
/** A request path for a log line, serials masked. */
const maskPath = (p) => String(p).replace(/[0-9A-Za-z]{12,}/g, maskSn);
/** Any serial (T8 and 14 more) in a log argument, masked. Errors and objects go as their printed form. */
const scrubLog = (a) => {
  if (typeof a === "string") return a.replace(/T8[0-9A-Za-z]{14}/g, maskSn);
  if (a !== null && typeof a === "object") return scrubLog(a instanceof Error ? (a.stack ?? a.message) : inspect(a));
  return a;
};
// Every log line, ours and the SDK's, goes through scrubLog: error text from the cloud or P2P often names the device.
const rawLogger = new ConsoleLogger(process.env.EUFY_LOG || "warn");
const logger = Object.fromEntries(
  ["debug", "info", "warn", "error"].map((level) => [level, (message, ...args) => rawLogger[level](scrubLog(message), ...args.map(scrubLog))]),
);
/** The console the libs log to, scrubbed the same way (they log at every level, so not gated by EUFY_LOG). */
const libLogger = Object.fromEntries(["log", "debug", "info", "warn", "error"].map((level) => [level, (...args) => console[level](...args.map(scrubLog))]));
// Event recordings played back from the HomeBase, cached as MP4 here (camera footage: keep it local).
const playback = new Playback(() => requireClient(), path.join(ROOT, ".playback-cache"), libLogger, {
  stationOf: async (sn) => (await deviceRecord(sn)).stationSn,
});
// The S4's live start names its lens (see lib/lens.mjs): without it the camera keeps whichever lens it was last
// asked for, and every view here expects both.
installLensHook(libLogger);

// ---------------------------------------------------------------------------------------------
// eufy client + login state machine
// ---------------------------------------------------------------------------------------------

/** @type {EufyMega | null} */
let eufy = null;
/** @type {{status: string, image?: string, retry?: boolean, method?: string, error?: string, email?: string}} */
let auth = { status: "logged-out" };
let authEmail;
let pushUp = null;

function applyLoginResult(r) {
  if (r.status === LoginStatus.Ok) {
    auth = { status: "ok", email: authEmail };
    if (authEmail) writeFileSync(ACCOUNT_FILE, JSON.stringify({ email: authEmail }));
  }
  else if (r.status === LoginStatus.Captcha) auth = { status: "captcha", image: r.image, retry: r.retry };
  else if (r.status === LoginStatus.TwoFactor) auth = { status: "2fa", method: r.method };
  else auth = { status: "error", error: `unexpected login status ${JSON.stringify(r)}` };
  broadcast({ type: "auth", auth: publicAuth() });
  return publicAuth();
}

function publicAuth() {
  return auth;
}

/**
 * After a restart, pick up the cached session without asking for the password again. The SDK adopts
 * a still-valid stored token with no network. If eufy later rejects it, the SDK can't silently
 * re-login (no password in memory), so `sessionExpired` fires and the page shows the login form.
 */
async function resumeSession() {
  let saved, account;
  try {
    saved = JSON.parse(readFileSync(SESSION_FILE, "utf8"));
    account = existsSync(ACCOUNT_FILE) ? JSON.parse(readFileSync(ACCOUNT_FILE, "utf8")) : {};
  } catch {
    return;
  }
  // tokenExpiresAt is unix seconds; keep a 5-minute margin like the SDK does.
  if (!saved?.authToken || !(saved.tokenExpiresAt * 1000 > Date.now() + 5 * 60_000)) return;
  const a = await startLogin(
    { email: account.email ?? "", password: "", country: saved.countryCode ?? "US" },
    { resume: true },
  );
  console.log(`resumed cached session: ${a.status}`);
}

/** Drop everything read for the signed-in account (sign-in as someone else, sign-out). */
function forgetAccount() {
  deviceRefs.clear();
  deviceFetchedAt.clear();
  recordCache.clear();
  listCache = null;
  listLoad = null;
  playback.clear();
  settingsSetHere.clear();
  stationTables.clear();
}

async function startLogin({ email, password, country }, { resume = false } = {}) {
  if (!resume && (!email || !password)) throw httpError(400, "email and password are required");
  if (eufy) await eufy.disconnect().catch(() => {});
  forgetAccount();
  authEmail = email;
  eufy = new EufyMega({
    email,
    password,
    countryCode: (country || "US").toUpperCase(),
    // Our own device id for a fresh login: eufy keeps one session per account + device id, and the SDK's
    // default (md5 of the email) is what other SDK-based clients use too, so they'd keep kicking each other
    // out. A resumed session keeps the id its token was issued for (from the store).
    ...(resume ? {} : { openudid: createHash("md5").update(`eufy-fix-server:${email}`).digest("hex").slice(0, 16) }),
    store: new FileSessionStore(SESSION_FILE),
    logger,
  });
  wireEvents(eufy);
  auth = { status: "logging-in" };
  try {
    return applyLoginResult(await eufy.login());
  } catch (e) {
    auth = { status: "error", error: errMsg(e) };
    throw e;
  }
}

async function continueLogin(fn) {
  if (!eufy) throw httpError(409, "no login in progress");
  try {
    return applyLoginResult(await fn(eufy));
  } catch (e) {
    auth = { status: "error", error: errMsg(e) };
    throw e;
  }
}

function wireEvents(client) {
  client.on("event", (e) => broadcast({ type: "event", ts: Date.now(), event: e }));
  client.on("p2pConnect", (sn) => broadcast({ type: "link", stationSn: sn, up: true }));
  client.on("p2pClose", (sn) => broadcast({ type: "link", stationSn: sn, up: false }));
  // Every station frame: the param tables in it are kept whole (the S4's zones are in the part the SDK drops).
  client.on("p2p", (f) => client === eufy && stationTables.noteFrame(f));
  client.on("pushConnect", () => {
    pushUp = true;
    broadcast({ type: "push", up: true });
  });
  client.on("pushDisconnect", () => {
    pushUp = false;
    broadcast({ type: "push", up: false });
  });
  client.on("sessionExpired", (err) => {
    auth = { status: "logged-out", error: `session expired: ${errMsg(err)}` };
    broadcast({ type: "auth", auth: publicAuth() });
  });
  client.on("error", (err) => logger.warn("[eufy] error:", errMsg(err)));
}

function requireClient() {
  if (!eufy || auth.status !== "ok") throw httpError(401, "not logged in");
  return eufy;
}

// ---------------------------------------------------------------------------------------------
// Devices
// ---------------------------------------------------------------------------------------------

/** Named device properties as plain values ({value, ts, …} entries unwrapped; unnamed "unknown_*" skipped). */
function primitiveProps(props) {
  const out = {};
  for (const [k, raw] of Object.entries(props ?? {})) {
    if (k.startsWith("unknown_")) continue;
    const v = raw !== null && typeof raw === "object" && "value" in raw ? raw.value : raw;
    if (v === null || ["string", "number", "boolean"].includes(typeof v)) out[k] = v;
  }
  return out;
}

const deviceRefs = new Map();
const deviceFetchedAt = new Map();
/** Per device: last raw param values seen, and a ring of changes (id, from, to) — for finding params the SDK doesn't name yet. */
const rawParams = new Map();
const rawChanges = new Map();
const RAW_LOG_MAX = 300;

/**
 * Get a Device and hold it. The SDK keeps only a weak reference to the latest Device it handed out
 * per serial and pushes live updates to that one, so every fetch must replace the held reference.
 */
async function device(sn) {
  // getDevice re-reads the cloud param list when the last read is a few seconds old (~700 ms), which
  // put a cloud round trip in front of every PTZ click. The held Device keeps receiving live updates,
  // so serve it and refresh in the background at most once a minute.
  requireClient(); // (a Device held from before a sign-out or an expired session is no longer ours to command)
  const held = deviceRefs.get(sn);
  if (held) {
    if (Date.now() - (deviceFetchedAt.get(sn) ?? 0) > 60_000) {
      deviceFetchedAt.set(sn, Date.now());
      fetchDevice(sn).catch((e) => logger.warn(`[eufy] refresh ${maskSn(sn)}:`, errMsg(e)));
    }
    return held;
  }
  return fetchDevice(sn);
}

async function fetchDevice(sn) {
  const client = requireClient();
  const dev = await client.getDevice(sn);
  if (client !== eufy) return dev; // logged out/in meanwhile
  deviceFetchedAt.set(sn, Date.now());
  if (deviceRefs.get(sn) !== dev) {
    deviceRefs.set(sn, dev);
    const apply = dev.applyParams.bind(dev);
    dev.applyParams = (params, ts) => {
      noteRawParams(sn, params, "live");
      return apply(params, ts);
    };
  }
  return dev;
}

/**
 * Record raw params from one source ("live" = pushed into the Device, "read" = full inspect read) and
 * log each change. Sources are tracked apart because they can disagree (cloud copy vs live report),
 * which would otherwise log the same flip-flop on every poll.
 */
function noteRawParams(sn, params, source) {
  if (!params || typeof params !== "object") return;
  const key = `${sn}|${source}`;
  let state = rawParams.get(key);
  const first = !state;
  if (!state) rawParams.set(key, (state = new Map()));
  let log = rawChanges.get(sn);
  if (!log) rawChanges.set(sn, (log = []));
  for (const [id, raw] of Object.entries(params)) {
    if (!/^\d+$/.test(id)) continue;
    const v = typeof raw === "object" ? JSON.stringify(raw) : String(raw);
    const prev = state.get(id);
    state.set(id, v);
    if (first || prev === v) continue;
    const change = { ts: Date.now(), source, id: Number(id), from: prev === undefined ? null : prev.slice(0, 200), to: v.slice(0, 200) };
    log.push(change);
    if (log.length > RAW_LOG_MAX) log.shift();
  }
}

/** Renames the HomeBase confirmed, shown until the cloud list has them too (or 10 minutes pass). */
const nameOverrides = new Map();

/** Never shown, wherever they appear (record keys, param names, keys inside JSON values). */
const SECRET = ["pwd", "passw", "secret", "token", "dsk", "wipn", "setup_code", "setup_id", "cipher", "private", "_key", "key_", "aes", "email", "phone"];
const RECORD_HIDDEN = ["avatar", "nick", "user_id", "cover_path", "url"];
const RECORD_HIDDEN_KEYS = new Set(["params", "member", "p2p_conn", "app_conn", "permission"]);
const isSecret = (k) => SECRET.some((x) => String(k).toLowerCase().includes(x));
const hiddenInRecord = (k) => {
  const l = String(k).toLowerCase();
  return isSecret(l) || RECORD_HIDDEN_KEYS.has(l) || l.endsWith("_did") || l.endsWith("did_list") || RECORD_HIDDEN.some((x) => l.includes(x));
};
function redactJson(v) {
  if (Array.isArray(v)) return v.map(redactJson);
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, isSecret(k) ? "•••" : redactJson(x)]));
  return v;
}
/** A cloud record flattened to "a.b" → text, secrets and account details left out. */
function flattenRecord(obj, prefix = "", out = {}) {
  for (const [k, v] of Object.entries(obj ?? {})) {
    if (hiddenInRecord(k)) continue;
    const key = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === "object" && !Array.isArray(v)) flattenRecord(v, key, out);
    else if (Array.isArray(v)) out[key] = JSON.stringify(redactJson(v));
    else if (v !== null && v !== undefined && v !== "") out[key] = String(v);
  }
  return out;
}
/** A param's value as text: JSON (or base64 JSON) decoded with its secrets masked. */
function paramText(v) {
  if (v === null || v === undefined) return "";
  if (typeof v === "object") return JSON.stringify(redactJson(v));
  const t = String(v).trim();
  if (t.startsWith("{") || t.startsWith("[")) {
    try { return JSON.stringify(redactJson(JSON.parse(t))); } catch { /* not JSON */ }
  }
  return t;
}

async function listDevices({ fresh = false } = {}) {
  requireClient();
  // The cached list (a minute at most): every open tab polls this. The page's own refresh asks for a fresh one.
  const list = await deviceList({ fresh });
  return Promise.all(
    list.map(async (d) => {
      const renamed = nameOverrides.get(d.sn);
      if (renamed && (renamed.name === d.name || Date.now() - renamed.at > 600_000)) nameOverrides.delete(d.sn);
      const base = {
        sn: d.sn,
        name: nameOverrides.get(d.sn)?.name || d.name || d.sn,
        model: d.model,
        deviceClass: d.deviceClass,
        stationSn: d.stationSn,
        motion: motionOf(d), // the card's quick motion-detection switch
      };
      try {
        const dev = await device(d.sn);
        const cam = dev.camera?.();
        return {
          ...base,
          capabilities: dev.capabilities,
          properties: primitiveProps(dev.getProperties()),
          canLive: typeof cam?.recordFragments === "function",
          canSnapshot: typeof cam?.snapshotStored === "function" || typeof cam?.snapshotLive === "function",
        };
      } catch (e) {
        return { ...base, capabilities: [], properties: {}, error: errMsg(e) };
      }
    }),
  );
}

const PTZ_DIRS = new Set(["left", "right", "up", "down"]);
// No "goto": on the S4 the goto frame is byte-identical to save and OVERWRITES an occupied slot. "preview" moves.
const PRESET_VERBS = new Set(["save", "delete", "preview", "setDefault"]);

async function ptzState(ptz, sn) {
  let presets = null;
  try {
    presets = (await ptz.preset().list?.({ timeoutMs: 8000 }))?.map((x) => ({ id: x.id, ...x.raw })) ?? null;
  } catch (e) {
    logger.warn("[ptz] preset list:", errMsg(e));
  }
  return {
    speed: ptz.rotationSpeed ?? null,
    zoom: typeof ptz.zoom === "function",
    sweep: typeof ptz.rotate360 === "function",
    aim: typeof ptz.zoom === "function", // zoom is offered on second-lens evidence; go-anywhere needs the wide lens
    ...(typeof ptz.zoom === "function" ? dualSettings(sn) : {}),
    presets,
  };
}

/**
 * Dual-lens "go anywhere" (the eufy app's bullseye): turn the PTZ to a point picked on the wide
 * (bullet) lens. From eufy's T8172 plugin (`camera_set_ptz_go_and_enlargement`): SET_PAYLOAD (1350)
 * sub-command 6475, `{func, id, x, y, w:0, h:0, camera_id}`. Found on the S4: func 1 = go (0 and 2 do
 * nothing), x/y = 0..1 of the wide image, camera_id 0 = the wide lens the point was picked on. The
 * bullet→PTZ linkage switch (6474) does not need to be on. The SDK has no member for it, so it goes
 * through the SDK's own command sink, the path its zoom (also a 1350 sub-command) takes.
 */
const PTZ_GO_ANYWHERE = 6475;

/**
 * S4 dual-lens settings, from eufy's T8172 plugin:
 *  - tracking (`ai_tracking_status`): 1700 wrapper, command 6016 `{value}` (the SDK's motionTracking
 *    write, which the SDK hides on the S4 for lack of `motion_track_status` evidence). Default on.
 *  - linkage (`camera_gun_ball_linkage_switch`): SET_PAYLOAD 1350 sub-command 6474 `{enable}`. The PTZ
 *    follows what the bullet lens detects. Default off.
 * The camera doesn't report either back as a param here, so the value shown is: the camera's report
 * if one arrives, else the last value set from this app (saved), else eufy's default.
 */
const DUAL_SETTINGS = {
  tracking: { param: "6016", def: true },
  linkage: { param: "6474", def: false },
};

function savedPtzState() {
  try {
    return JSON.parse(readFileSync(PTZ_STATE_FILE, "utf8"));
  } catch {
    return {};
  }
}

function dualSettings(sn) {
  const saved = savedPtzState()[sn] ?? {};
  const out = {};
  for (const [name, { param, def }] of Object.entries(DUAL_SETTINGS)) {
    const reported = rawParams.get(`${sn}|live`)?.get(param) ?? rawParams.get(`${sn}|read`)?.get(param);
    if (reported !== undefined) out[name] = { value: reported === "1", source: "camera" };
    else if (typeof saved[name] === "boolean") out[name] = { value: saved[name], source: "set here" };
    else out[name] = { value: def, source: "default" };
  }
  return out;
}

async function setDualSetting(sn, name, value) {
  const channel = await deviceChannel(sn);
  const cmd =
    name === "tracking"
      ? { kind: "set-json", param: 6016, data: { value: value ? 1 : 0 } }
      : { kind: "set-payload", cmd: 6474, payload: { enable: value ? 1 : 0 }, channel, mValue3: 0, form: "auto" };
  await requireClient().commandSinkFor(sn).dispatch(cmd);
  const all = savedPtzState();
  all[sn] = { ...all[sn], [name]: value };
  writeFileSync(PTZ_STATE_FILE, JSON.stringify(all, null, 2));
}

/**
 * Pan/tilt calibration (`ptz_calibrate`, plugin parser v2 for the T8172): SET_PAYLOAD sub-command 6251
 * `{res:0}`; the camera sweeps its motors and reports on a 1351 notify for 6251, where
 * `error_info === -503` is the plugin's "done". Up to 60 s.
 */
async function ptzCalibrate(sn) {
  const t0 = Date.now();
  const reply = await requireClient().p2pQuery(sn, 6251, { payload: { res: 0 }, timeoutMs: 70_000 });
  return { calibrated: reply?.error_info === -503, errorInfo: reply?.error_info ?? null, ms: Date.now() - t0 };
}

// ---------------------------------------------------------------------------------------------
// Camera settings: live view resolution, timed snapshots, motion detection
// ---------------------------------------------------------------------------------------------

/**
 * A few of the settings eufy's app offers, from its per-model plugin scripts (T8172 = S4, T8160 = eufyCam 3 family,
 * T8600 = Garage) and the cloud's thing description: the Android app's DeviceSpecs table. A write is one P2P frame
 * through the SDK's command sink, settled on the HomeBase's answer; then the cloud's copy of the param is updated as
 * eufy's app does (else the cloud hands the old value back to the camera when it next restarts).
 */
const settingsFamily = (model) => {
  const m = String(model ?? "").trim().toUpperCase();
  return m.startsWith("T8172") ? "s4" : m.startsWith("T8160") ? "battery" : m.startsWith("T8600") ? "garage" : null;
};

/** A param's value as a whole number ("1", "60", "true"), or null. */
function paramNum(v) {
  if (v == null) return null;
  const t = String(v).trim().replace(/^"|"$/g, "");
  if (/^-?\d+(\.\d+)?$/.test(t)) return Math.trunc(Number(t));
  return t.toLowerCase() === "true" ? 1 : t.toLowerCase() === "false" ? 0 : null;
}
const paramOnOff = (v) => {
  const n = paramNum(v);
  return n == null ? null : n !== 0 ? 1 : 0;
};

/** A JSON param: an object already, plain JSON (the station table's copy) or base64 JSON (the cloud's). */
function paramJson(v) {
  if (v == null) return null;
  if (typeof v === "object") return v;
  let text = String(v).trim();
  if (!text) return null;
  if (!text.startsWith("{")) {
    if (!/^[A-Za-z0-9+/=_-]+$/.test(text)) return null;
    text = Buffer.from(text, "base64").toString("utf8").trim();
  }
  try {
    const o = JSON.parse(text);
    return o && typeof o === "object" && !Array.isArray(o) ? o : null;
  } catch {
    return null;
  }
}

/** 2730's view mode in force: mode_0 when cur_mode is 0, 1, -1 or missing, else mode_1 (the plugin's `_assignLive2730`). */
const activeMode2730 = (o) => {
  const m = paramNum(o.cur_mode);
  return m == null || m === 0 || m === 1 || m === -1 ? "mode_0" : "mode_1";
};
const quality2730 = (v) => {
  const o = paramJson(v);
  return o ? paramNum(o[activeMode2730(o)]?.quality) : null;
};
/** 6453 `{enable, interval}` as the interval in seconds, 0 = off. */
const snapshotOf = (v) => {
  const o = paramJson(v);
  const on = paramNum(o?.enable);
  if (on == null) return null;
  return on === 0 ? 0 : (paramNum(o.interval) ?? 1800);
};

const choices = (...list) => list.map(([value, label, short]) => ({ value, label, short }));
const LIVE_RES_S4 = choices([0, "Auto", "Auto"], [4, "4K Ultra", "4K"], [3, "2K HD", "2K"], [2, "Full HD (1080p)", "1080p"], [1, "720p", "720p"]);
const LIVE_RES_BATTERY = choices([5, "Auto", "Auto"], [10, "4K Ultra", "4K"], [8, "High", "High"], [7, "Medium", "Med"], [6, "Low", "Low"]);
const SNAPSHOT_CHOICES = choices([0, "Off", "Off"], [600, "Every 10 min", "10 min"], [900, "Every 15 min", "15 min"], [1800, "Every 30 min", "30 min"], [3600, "Every hour", "1 h"]);
const ON_OFF = choices([1, "On", "On"], [0, "Off", "Off"]);
const base64 = (text) => Buffer.from(text, "utf8").toString("base64");

/**
 * This model's settings, each with `read(params)` (the value, or null when the camera reports none) and
 * `plan(value, {channel, params})` → `{cmd, cloud: [[param, text]], table: {param: text}}`: the SDK command, the cloud
 * upload after it, and what this server shows until the camera or the cloud reports the new value.
 */
function cameraSettingSpecs(model) {
  const fam = settingsFamily(model);
  const specs = [];
  if (fam === "s4") {
    // 1350 / 2730 (multicamSetVideoQuailty) `{quality, mode: -1, primary_view: -1}`; 2730 holds
    // `{mode_0: {quality}, mode_1: {quality}, cur_mode}`, uploaded with the active mode's quality changed.
    specs.push({
      key: "liveResolution", group: "Video", label: "Live view resolution", options: LIVE_RES_S4,
      read: (p) => quality2730(p.get("2730")),
      plan: (v, { channel, params }) => {
        const cmd = { kind: "set-payload", cmd: 2730, payload: { quality: v, mode: -1, primary_view: -1 }, channel, mValue3: 0, form: "auto" };
        const cur = paramJson(params.get("2730"));
        if (!cur) return { cmd, cloud: [], table: { 2730: JSON.stringify({ mode_0: { quality: v } }) } };
        const mode = activeMode2730(cur);
        const inner = cur[mode] && typeof cur[mode] === "object" ? cur[mode] : {};
        const text = JSON.stringify({ ...cur, [mode]: { ...inner, quality: v } });
        return { cmd, cloud: [[2730, base64(text)]], table: { 2730: text } };
      },
    });
    // 1350 / 6453 (APP_CMD_SET_SNAPSHOT, "Smart Snapshot") `{enable, interval (s)}`; off keeps eufy's default 1800.
    specs.push({
      key: "snapshot", group: "Recording", label: "Timed snapshots", help: "A still picture on the HomeBase every so often", options: SNAPSHOT_CHOICES,
      read: (p) => snapshotOf(p.get("6453")),
      plan: (v, { channel }) => {
        const payload = { enable: v > 0 ? 1 : 0, interval: v > 0 ? v : 1800 };
        const text = JSON.stringify(payload);
        return { cmd: { kind: "set-payload", cmd: 6453, payload, channel, mValue3: 0, form: "auto" }, cloud: [[6453, base64(text)]], table: { 6453: text } };
      },
    });
  }
  if (fam === "battery") {
    // 1705 (STREAMING_QUALITY_OTHER) as the direct `[channel][value][account_id]` frame; 0–3 read as their +5 match.
    specs.push({
      key: "liveResolution", group: "Video", label: "Live view resolution", options: LIVE_RES_BATTERY,
      read: (p) => {
        const n = paramNum(p.get("1705"));
        return n != null && n >= 0 && n <= 3 ? n + 5 : n;
      },
      plan: (v, { channel }) => ({ cmd: { kind: "set-param", param: 1705, value: v, form: "direct-binary", channel }, cloud: [[1705, String(v)]], table: { 1705: String(v) } }),
    });
  }
  if (fam === "s4" || fam === "garage") {
    // 1700 `{commandType: 6040, data: {status}}` (INDOOR_MOTION_ENABLE).
    specs.push({
      key: "motionDetection", group: "Detection", label: "Motion detection", kind: "switch", options: ON_OFF,
      read: (p) => paramOnOff(p.get("6040")),
      plan: (v, { channel }) => ({ cmd: { kind: "set-json", param: 6040, data: { status: v }, channel }, cloud: [[6040, String(v)]], table: { 6040: String(v) } }),
    });
  } else if (fam === "battery") {
    // 1011 (CAMERA_PIR) as the direct frame `{enable}`.
    specs.push({
      key: "motionDetection", group: "Detection", label: "Motion detection", kind: "switch", options: ON_OFF,
      read: (p) => paramOnOff(p.get("1011")) ?? paramOnOff(p.get("6040")),
      plan: (v, { channel }) => ({ cmd: { kind: "set-param", param: 1011, value: v, form: "direct-binary", channel }, cloud: [[1011, String(v)]], table: { 1011: String(v) } }),
    });
  }
  return specs;
}

/** sn → Map(param id → {value, at}): values set here, shown until the camera or the cloud reports a newer one. */
const settingsSetHere = new Map();

/** A device's params (id as text → value): the cloud record's, then the camera's live reports, then what was set here. */
function cameraParams(rec) {
  const sn = rec.sn;
  const out = new Map(Object.entries(rec.params ?? {}).map(([id, v]) => [String(id), v]));
  for (const [id, v] of rawParams.get(`${sn}|live`) ?? []) out.set(id, v);
  const cloudAt = rec.paramUpdatedAt ?? {};
  for (const [id, s] of settingsSetHere.get(sn) ?? []) {
    if ((Number(cloudAt[id]) || 0) * 1000 > s.at) continue;
    if ((rawChanges.get(sn) ?? []).some((c) => c.source === "live" && String(c.id) === id && c.ts > s.at)) continue;
    out.set(id, s.value);
  }
  return out;
}

/** Motion detection on (true) / off (false) for a camera's card, or null (unknown, or not offered here). */
function motionOf(rec) {
  const spec = cameraSettingSpecs(rec?.model).find((s) => s.key === "motionDetection");
  const v = spec ? spec.read(cameraParams(rec)) : null;
  return v == null ? null : v !== 0;
}

/** The model's settings with their current values; ones the camera reports no value for are left out. */
async function cameraSettings(sn) {
  const rec = await deviceRecord(sn);
  const params = cameraParams(rec);
  return cameraSettingSpecs(rec.model)
    .map((s) => ({ key: s.key, group: s.group, label: s.label, kind: s.kind ?? "choice", help: s.help ?? null, options: s.options, value: s.read(params) }))
    .filter((s) => s.value != null);
}

/** Set one of them (the user's own choice): the frame, the HomeBase's answer, then the cloud copy in the background. */
async function setCameraSetting(sn, key, value) {
  const client = requireClient();
  const rec = await deviceRecord(sn);
  const spec = cameraSettingSpecs(rec.model).find((s) => s.key === key);
  if (!spec) throw httpError(400, "that setting can't be changed on this camera");
  if (!Number.isInteger(value) || !spec.options.some((o) => o.value === value)) throw httpError(400, `${spec.label}: not one of its choices`);
  const channel = await deviceChannel(sn);
  const plan = spec.plan(value, { channel, params: cameraParams(rec) });
  await client.commandSinkFor(sn).dispatch(plan.cmd);
  const at = Date.now();
  let set = settingsSetHere.get(sn);
  if (!set) settingsSetHere.set(sn, (set = new Map()));
  for (const [id, v] of Object.entries(plan.table)) set.set(String(id), { value: v, at });
  logger.info(`[control ${maskSn(sn)}] ${key} set to ${value}`);
  storeParamsInCloud(client, sn, rec.stationSn ?? sn, key, plan.cloud);
  return value;
}

/**
 * Store device params in eufy's cloud copy, as eufy's app does after a setting write the device accepted: the plugins'
 * `{path: "v3/app/upload_devs_params", domain: "eufy_security", body: {device_sn, station_sn, params}}`. Only after a
 * change the user made; one retry 30 s later.
 */
function storeParamsInCloud(client, sn, stationSn, what, params) {
  if (!params.length) return;
  const body = { device_sn: sn, station_sn: stationSn, params: params.map(([type, value]) => ({ param_type: type, param_value: String(value) })) };
  const ids = params.map(([type]) => type).join(",");
  (async () => {
    for (let attempt = 0; attempt < 2; attempt++) {
      if (client !== eufy) return;
      try {
        await client.mega.securityAppPost("/v3/app/upload_devs_params", body);
        logger.info(`[control ${maskSn(sn)}] ${what} stored in the cloud (param ${ids})`);
        return;
      } catch (e) {
        logger.warn(`[control ${maskSn(sn)}] storing ${what} in the cloud failed${attempt === 0 ? ", trying again in 30 s" : " again; the camera has it, the cloud copy may not"}: ${maskPath(errMsg(e))}`);
        if (attempt === 0) await new Promise((r) => setTimeout(r, 30_000));
      }
    }
  })();
}

// ---------------------------------------------------------------------------------------------
// Activity zones (lib/zones.mjs), read from the HomeBase's own param table (lib/station-table.mjs)
// ---------------------------------------------------------------------------------------------

/** Each station's last param table: the SDK asks for one at every session start, and a fresh read asks again. */
const stationTables = new StationTables();

/**
 * The param table of `sn`'s station: the held one, unless `fresh` or none came yet. Then the SDK's own table query
 * (read-only, the one it sends at every session start) goes on the station's session, and the 1103 answer is waited
 * for up to 6 s.
 */
async function stationTable(sn, { fresh = false } = {}) {
  const client = requireClient();
  const st = (await deviceRecord(sn)).stationSn;
  if (!fresh && stationTables.get(st)) return stationTables.get(st);
  const next = stationTables.next(st, 6000);
  const { session } = await client.p2p.resolveSession(sn, { waitLevel2: true });
  if (!fresh && stationTables.get(st)) return stationTables.get(st); // it came with the session's start
  session.sendRawLevel2Bytes(STATION_TABLE_QUERY, 0, CAMERA_INFO, 8);
  return (await next) ?? stationTables.get(st);
}

/**
 * A camera's zone params and its zones (`readZones`): the station table's entries for its channel over the cloud copy
 * and live reports. 404 for a camera without zones here (another model, or one not on a HomeBase).
 */
async function zoneState(sn, { fresh = false } = {}) {
  const rec = await deviceRecord(sn);
  if (!zoneLimits(rec.model) || !rec.stationSn || rec.stationSn === sn) throw httpError(404, "this camera has no activity zones here");
  const channel = await deviceChannel(sn);
  let own = {};
  try {
    own = (await stationTable(sn, { fresh }))?.get(channel) ?? {};
  } catch (e) {
    logger.warn(`[zones ${maskSn(sn)}] no station table: ${maskPath(errMsg(e))}`);
  }
  const params = { ...Object.fromEntries(cameraParams(rec)), ...own };
  return { rec, channel, params, zones: readZones(rec.model, params, Object.keys(own).length > 0) };
}

/** The page's `{lens, position, zones: [{points: [{x, y}]}]}` as a list for `zonePlan` (which checks the rest). */
function zoneListOf(body) {
  const lens = body?.lens;
  if (lens !== 0 && lens !== 1) throw httpError(400, "lens must be 0 or 1");
  const position = body.position ?? null;
  if (position !== null && !Number.isInteger(position)) throw httpError(400, "position must be a whole number or null");
  if (!Array.isArray(body.zones) || body.zones.length > 16) throw httpError(400, "zones must be a list");
  const zones = body.zones.map((z) => ({ points: (Array.isArray(z?.points) ? z.points.slice(0, 16) : []).map((p) => ({ x: Number(p?.x), y: Number(p?.y) })) }));
  return { lens, position, zones };
}

/**
 * Replace one list of activity zones (the user's own Save): the plan's frame, the HomeBase's answer, the held table
 * and then the cloud copy, as for the camera settings. A frame the HomeBase doesn't answer counts as done only when a
 * fresh table shows the new zones (a battery camera may be asleep). Answers the zones as they are now held.
 */
async function setCameraZones(sn, body) {
  const client = requireClient();
  const list = zoneListOf(body);
  // Read the table fresh: another app may have changed the zones, and the S4's cloud upload carries its other lens and
  // positions as held. Those are only in the station's table (not the cloud copy), so an S4 write waits for it.
  const { rec, channel, params, zones } = await zoneState(sn, { fresh: true });
  if (zones.perPosition && !zones.fromStation) throw httpError(503, "the HomeBase's own table hasn't arrived yet, so the S4's other lens can't be kept; try again in a moment");
  let plan;
  try {
    plan = zonePlan({ model: rec.model, channel, params, account: rec.raw?.member?.admin_user_id ?? client.mega?.auth?.userId }, list);
  } catch (e) {
    throw httpError(400, errMsg(e));
  }
  const w = plan.wire;
  try {
    if (w.kind === "json-raw") {
      // 1204's bare JSON carries the account as `account`, which the SDK's set-json-raw (`account_id`) can't send.
      await client.p2p.replayLevel2Send(
        sn, `activity zones ${w.cmd}`,
        ({ session, accountId }) => session.sendRawLevel2(JSON.stringify({ [w.accountKey]: accountId, ...w.fields }), w.channel, w.cmd),
        undefined, { commandId: w.cmd, channel: w.channel },
      );
    } else {
      await client.commandSinkFor(sn).dispatch(w);
    }
  } catch (e) {
    if (e?.name !== "CommandResultError") throw e;
    if (e.code !== undefined) throw httpError(502, `the HomeBase refused it (code ${e.code})`);
    const t = await stationTable(sn, { fresh: true }).catch(() => null);
    if (!t?.get(channel) || !plan.check(t.get(channel))) throw httpError(504, "the HomeBase didn't confirm it (the camera may be asleep or out of reach)");
  }
  for (const [id, v] of Object.entries(plan.table)) stationTables.update(rec.stationSn, channel, id, v);
  logger.info(`[control ${maskSn(sn)}] activity zones set (lens ${list.lens}${list.position != null ? `, position ${list.position}` : ""}, ${list.zones.length} zones)`);
  storeParamsInCloud(client, sn, rec.stationSn, "activity zones", plan.cloud);
  return (await zoneState(sn)).zones;
}

// Device records change rarely (name, channel, station); keep them a minute so a playback start or
// a seek doesn't wait on a cloud round trip.
const recordCache = new Map(); // sn → {rec, at}
let listCache = null; // {list, at, client}
let listLoad = null; // {job, client}: the cloud list in flight, shared by everyone who asks meanwhile
/** The account's device records, from the cloud at most once a minute (a list is 1 + one-per-house POSTs). `fresh` skips the cache. */
async function deviceList({ fresh = false } = {}) {
  const client = requireClient();
  if (!fresh && listCache?.client === client && Date.now() - listCache.at < 60_000) return listCache.list;
  if (!listLoad || listLoad.client !== client) {
    const job = client.getDevices().then((list) => {
      if (client === eufy) {
        listCache = { list, at: Date.now(), client };
        for (const d of list) recordCache.set(d.sn, { rec: d, at: Date.now() });
      }
      return list;
    }).finally(() => {
      if (listLoad?.job === job) listLoad = null;
    });
    listLoad = { job, client };
  }
  return listLoad.job;
}
/**
 * One device's cloud record. A held one is served whatever its age, and refreshed in the background once it is a
 * minute old: live starts read it, and waiting on the cloud there put a round trip in front of every start after a
 * minute idle. Only a device not held yet (first use, or after a rename) waits for the list.
 */
async function deviceRecord(sn) {
  const hit = recordCache.get(sn);
  if (hit) {
    if (Date.now() - hit.at >= 60_000) {
      hit.at = Date.now(); // (a failed refresh is tried again a minute later, not on every call)
      deviceList().catch((e) => logger.warn("[eufy] device list refresh:", errMsg(e)));
    }
    return hit.rec;
  }
  const list = await deviceList();
  const rec = list.find((d) => d.sn === sn);
  if (!rec) throw httpError(404, `no device ${sn}`);
  return rec;
}

async function deviceChannel(sn) {
  const rec = await deviceRecord(sn);
  const channel = Number(rec?.channel ?? rec?.raw?.device_channel);
  if (!Number.isInteger(channel)) throw httpError(500, `no channel for ${sn}`);
  return channel;
}

// Measured on this S4 (2026-12-05): landing error of an aimed point in the PTZ frame at 1×, by the
// target's height in the wide view. x error is ~constant.
const AIM_ERR_X = 0.04;
const AIM_ERR_Y = [ // [wide y, error]
  [0.3, -0.21],
  [0.55, -0.096],
  [0.8, -0.067],
];

function correctAim(x, y) {
  const t = AIM_ERR_Y;
  let ey;
  if (y <= t[0][0]) ey = t[0][1];
  else if (y >= t.at(-1)[0]) ey = t.at(-1)[1];
  else {
    const i = t.findIndex(([ty]) => ty >= y);
    const [y0, e0] = t[i - 1], [y1, e1] = t[i];
    ey = e0 + ((y - y0) / (y1 - y0)) * (e1 - e0);
  }
  const clamp = (v) => Math.min(1, Math.max(0, v));
  return [clamp(x + AIM_ERR_X), clamp(y + ey)];
}

async function ptzAim(sn, x, y) {
  if (!(x >= 0 && x <= 1 && y >= 0 && y <= 1)) throw httpError(400, "x and y must be 0..1");
  const channel = await deviceChannel(sn);
  // The camera's own wide→PTZ mapping misses: at 1× the target lands ~4% right of and 6–21% above
  // the PTZ centre (more toward the horizon), and zoom multiplies the miss. The PTZ at 1× sees the same
  // scale as the wide lens, so aiming at the point shifted by the measured miss centres it.
  [x, y] = correctAim(x, y);
  const round = (v) => Math.round(v * 1000) / 1000;
  await requireClient().commandSinkFor(sn).dispatch({
    kind: "set-payload",
    cmd: PTZ_GO_ANYWHERE,
    payload: { func: 1, id: 0, x: round(x), y: round(y), w: 0, h: 0, camera_id: 0 },
    channel,
    mValue3: 0,
    form: "auto",
  });
}

async function ptzAct(ptz, body, sn) {
  const op = String(body.op ?? "");
  if (op === "tracking" || op === "linkage") {
    await setDualSetting(sn, op, body.value === true);
    return dualSettings(sn);
  } else if (op === "calibrate") {
    return await ptzCalibrate(sn);
  } else if (op === "aim") {
    await ptzAim(sn, Number(body.x), Number(body.y));
  } else if (op === "move") {
    const dir = String(body.dir);
    if (!PTZ_DIRS.has(dir)) throw httpError(400, "dir must be left/right/up/down");
    // `zoom` shrinks the step: the camera divides its turn by it (the app sends the current zoom level).
    const z = Number(body.zoom);
    if (z > 0 && z !== 1) await ptz.rotate(dir, Math.min(Math.max(z, 1), 16));
    else await ptz[dir]();
  } else if (op === "sweep") {
    if (typeof ptz.rotate360 !== "function") throw httpError(400, "no 360° pan on this camera");
    await ptz.rotate360();
  } else if (op === "speed") {
    const v = Number(body.value);
    if (![1, 2, 3, 4, 5].includes(v)) throw httpError(400, "speed must be 1–5");
    await ptz.setRotationSpeed(v);
  } else if (op === "zoom") {
    const v = Number(body.value);
    if (typeof ptz.zoom !== "function") throw httpError(400, "no zoom on this camera");
    if (!(v >= 1 && v <= 16)) throw httpError(400, "zoom must be 1–16");
    const r = body.region;
    const region = r && typeof r === "object"
      ? { x: Number(r.x) || 0, y: Number(r.y) || 0, w: Number(r.w) || 0, h: Number(r.h) || 0, offset: r.offset !== false, orgZoom: Number(r.orgZoom) || 0 }
      : undefined;
    await ptz.zoom(v, region);
  } else if (op === "preset") {
    const verb = String(body.verb), id = Number(body.id);
    if (!PRESET_VERBS.has(verb) || !Number.isInteger(id) || id < 0 || id > 15) throw httpError(400, "bad preset verb/id");
    await ptz.preset()[verb](id);
  } else throw httpError(400, `unknown op ${op}`);
  return {};
}

async function snapshot(sn, live) {
  const client = requireClient();
  const cam = (await device(sn)).camera?.();
  if (!cam) throw httpError(404, "not a camera");
  if (!live && cam.snapshotStored) {
    try {
      return await cam.snapshotStored();
    } catch (e) {
      if (!(e instanceof StoredSnapshotUnavailableError)) throw e;
      throw httpError(404, `no stored snapshot (${e.reason ?? "unavailable"})`);
    }
  }
  // A plain (non-live) request never wakes the camera: a battery camera would be woken every time the
  // Cameras page refreshes its pictures.
  if (!live) throw httpError(404, "no stored snapshot on this camera");
  if (!cam.snapshotLive) throw httpError(404, "live snapshot not supported");
  const rec = await deviceRecord(sn);
  applyLens(rec, lensOf(rec)); // an S4 start names its lens (the current one, else both)
  const r = await cam.snapshotLive({ timeoutMs: 15000 });
  return r.jpeg;
}

// ---------------------------------------------------------------------------------------------
// Live video: one WebSocket per viewer, fMP4 fragments as binary messages
// ---------------------------------------------------------------------------------------------

async function streamLive(ws, sn, { rawInit = false, keepAudio = false, lens = "both" } = {}) {
  const client = requireClient();
  const dev = await device(sn);
  if (ws.readyState !== ws.OPEN) return; // closed while the device was fetched: don't start a stream for nobody
  const cam = dev.camera?.();
  if (!cam?.recordFragments) throw new Error("this device has no live stream");
  const record = await deviceRecord(sn);
  // (Again: the record can take a cloud round trip, and a socket closed meanwhile has already had its close event,
  // so the stream started below would never be stopped and would keep a battery camera awake for nobody.)
  if (ws.readyState !== ws.OPEN) return;
  applyLens(record, lens);

  const rec = cam.recordFragments({ fragmentSeconds: 0.5 });
  let closed = false;
  ws.on("close", () => {
    closed = true;
    rec.stop();
  });
  // Battery cameras stop after a budget unless extended — keep going while someone is watching.
  rec.on("budget", (notice) => {
    if (!closed) notice.extend();
  });

  const t0 = Date.now();
  let videoTrackId = null; // set when we strip audio (see lib/fmp4-video-only.mjs for why)
  // Backpressure: a viewer that can't keep up loses fragments up to the next one opening on a keyframe (the ones
  // between need what's dropped), rather than falling further and further behind.
  const HIGH = 4 * 1024 * 1024;
  const LOW = 512 * 1024;
  let skipping = false;
  for await (const frag of rec) {
    if (closed) break;
    if (frag.init) {
      let init = rawInit ? frag.init : allowInBandParameterSets(frag.init);
      if (!keepAudio) {
        const stripped = videoOnlyInit(init);
        if (stripped) ({ init, videoTrackId } = stripped);
      }
      const codecs = codecsFromInit(init);
      send(ws, { type: "init", codecs, startupMs: Date.now() - t0 });
      ws.send(init);
    }
    if (!skipping && ws.bufferedAmount > HIGH) skipping = true;
    else if (skipping && frag.keyframe && ws.bufferedAmount < LOW) skipping = false;
    if (frag.data.length && !skipping) ws.send(videoTrackId === null ? frag.data : videoOnlyFragment(frag.data, videoTrackId));
  }
  if (!closed) send(ws, { type: "ended" });
}

// ---------------------------------------------------------------------------------------------
// Low-latency live video: every access unit is forwarded the moment it arrives, for the browser to
// decode with WebCodecs. No fragmenting, so no waiting for a whole GOP (~2 s) before anything moves.
//
// Binary message = 16-byte header + payload:
//   [0] kind: 1 = video (Annex-B access unit), 2 = audio
//   [1] flags: bit0 = keyframe (video)
//   [2] audio codec: 0 = aac-lc (ADTS), 1 = g711a, 2 = aac-eld
//   [3] reserved
//   [4..7]  sourceTimestamp (u32 BE, camera clock, unit unspecified; 0 if absent)
//   [8..15] server receive time (f64 BE, ms since epoch) — the browser runs on the same clock here
// JSON messages: {type:"config", codec, width, height} before the first frame of each geometry,
// {type:"error"}, {type:"ended"}.
// ---------------------------------------------------------------------------------------------

const AUDIO_CODEC_ID = { "aac-lc": 0, g711a: 1, "aac-eld": 2 };

/** `wallMs` (default: now) fills bytes 8..15: the server receive time live, the recorded time in playback. */
function frameMessage(kind, flags, audioCodec, sourceTimestamp, data, wallMs = Date.now()) {
  const head = Buffer.alloc(16);
  head[0] = kind;
  head[1] = flags;
  head[2] = audioCodec;
  head.writeUInt32BE((sourceTimestamp ?? 0) >>> 0, 4);
  head.writeDoubleBE(wallMs, 8);
  return Buffer.concat([head, data]);
}

async function streamFrames(ws, sn, { lens = "both" } = {}) {
  const client = requireClient();
  const dev = await device(sn);
  if (ws.readyState !== ws.OPEN) return; // closed while the device was fetched
  const cam = dev.camera?.();
  if (!cam?.live) throw new Error("this device has no live stream");
  const rec = await deviceRecord(sn);
  if (ws.readyState !== ws.OPEN) return; // closed during that too (its close event is gone: nothing would stop the stream)
  const lensCam = isLensCamera(rec);
  applyLens(rec, lens);
  // Both lenses on the S4: the start brings whichever single lens the camera was last left on, and the 6202 that
  // follows the first frame turns it into the stacked picture ~0.35 s later. Hold the single-lens frames back until
  // 2.5 s after the first frame (stacked ones pass meanwhile), so the picture doesn't jump from one layout to the
  // other. (A viewer joining a stream already showing both gets its stacked keyframe at once.)
  const holdForBoth = () => (lensCam && lensOf(rec) === "both" ? { until: null } : null);
  let hold = holdForBoth();
  // A lens change from the page while the stream runs: switched in place on the camera's stream.
  ws.on("message", (m) => {
    let j;
    try {
      j = JSON.parse(String(m));
    } catch {
      return;
    }
    if (j?.type !== "lens" || !lensCam || !LENSES.includes(j.lens)) return;
    if (applyLens(rec, j.lens) !== "unchanged") hold = holdForBoth();
  });

  const abort = new AbortController();
  let closed = false;
  ws.on("close", () => {
    closed = true;
    abort.abort();
  });

  const t0 = Date.now();
  const stream = await cam.live({ signal: abort.signal });
  if (closed) {
    stream.stop();
    return;
  }
  ws.on("close", () => stream.stop());

  // Backpressure: if the browser can't keep up, pause this consumer. The SDK then drops the backlog
  // and resumes at the next keyframe instead of letting latency pile up.
  const HIGH = 4 * 1024 * 1024;
  const LOW = 512 * 1024;
  let paused = false;
  const drainTimer = setInterval(() => {
    if (paused && ws.bufferedAmount < LOW) {
      paused = false;
      stream.resume();
    }
  }, 50);
  ws.on("close", () => clearInterval(drainTimer));
  const out = (buf) => {
    if (ws.readyState !== ws.OPEN) return;
    ws.send(buf);
    if (!paused && ws.bufferedAmount > HIGH) {
      paused = true;
      stream.pause();
    }
  };

  let first = true;
  // The geometry comes from each keyframe's SPS (the SDK announces it ahead of the frame that carries it); it's
  // passed on just before the first frame sent in it, so a held-back frame's size never reaches the page.
  let cfg = null;
  let sentCfg = "";
  stream.on("video-config", (c) => (cfg = c));
  stream.on("video", (frame) => {
    if (hold) {
      // Within the window only stacked frames pass (a stale stacked keyframe can come ahead of the single-lens
      // ones still running); after it, anything does. Each time frames were dropped, a keyframe comes first.
      const now = Date.now();
      hold.until ??= now + 2500;
      const stacked = !!cfg && cfg.height > cfg.width * 0.9;
      if (now < hold.until && !stacked) {
        hold.needKey = true;
        return;
      }
      if (hold.needKey !== false && !frame.keyframe) return;
      hold.needKey = false;
      if (now >= hold.until) hold = null;
    }
    const ck = cfg ? `${cfg.codec}/${cfg.width}x${cfg.height}` : "";
    if (cfg && ck !== sentCfg) {
      sentCfg = ck;
      send(ws, { type: "config", ...cfg });
    }
    if (first) {
      first = false;
      send(ws, { type: "first-frame", startupMs: Date.now() - t0 });
    }
    out(frameMessage(1, frame.keyframe ? 1 : 0, 0, frame.sourceTimestamp, frame.data));
  });
  stream.on("audio", (frame) => {
    out(frameMessage(2, 0, AUDIO_CODEC_ID[frame.codec] ?? 255, 0, frame.data));
  });
  stream.on("budget", (notice) => {
    if (!closed) notice.extend();
  });
  stream.on("error", (e) => {
    send(ws, { type: "error", error: errMsg(e), name: e?.name, stage: e?.stage, reason: e?.reason });
    ws.close();
  });
  stream.on("stop", () => {
    if (!closed) {
      send(ws, { type: "ended" });
      ws.close();
    }
  });
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".ico": "image/x-icon",
};

const CONTROL_PROPERTIES = new Set(["nightVision"]);

function httpError(status, message) {
  return Object.assign(new Error(message), { status });
}
const errMsg = (e) => (e instanceof Error ? e.message : String(e));

/**
 * Host names this server answers to. Bound to loopback, only loopback names: otherwise a page on some other
 * site could point its own name at 127.0.0.1 (DNS rebinding) and pass the same-origin check. Extra names (a
 * tunnel or reverse proxy in front) go in ALLOWED_HOSTS, comma-separated.
 */
const LOOPBACK = HOST === "127.0.0.1" || HOST === "localhost" || HOST === "::1";
const ALLOWED_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]", ...String(process.env.ALLOWED_HOSTS ?? "").split(",").map((h) => h.trim().toLowerCase()).filter(Boolean)]);
function hostAllowed(host) {
  if (!LOOPBACK) return true; // listening beyond loopback on purpose (the startup warning says so)
  const name = String(host ?? "").toLowerCase().replace(/:\d+$/, "");
  return ALLOWED_HOSTS.has(name);
}

/** Reject cross-site requests (another tab's page can't drive this server through your browser). */
function sameOrigin(req) {
  if (!hostAllowed(req.headers.host)) return false;
  // Browsers mark a subresource or fetch from another site; following a link here (a navigation) is fine.
  if (req.headers["sec-fetch-site"] === "cross-site" && req.headers["sec-fetch-mode"] !== "navigate") return false;
  const origin = req.headers.origin;
  if (!origin) return true;
  try {
    return new URL(origin).host === req.headers.host;
  } catch {
    return false;
  }
}

async function readJson(req) {
  let body = "";
  for await (const chunk of req) {
    body += chunk;
    if (body.length > 64 * 1024) throw httpError(413, "body too large");
  }
  try {
    return body ? JSON.parse(body) : {};
  } catch {
    throw httpError(400, "invalid JSON");
  }
}

/** Serve a file with HTTP Range support, so the browser can seek inside a clip. */
function serveFile(req, res, file, type) {
  const size = statSync(file).size;
  const m = /^bytes=(\d*)-(\d*)$/.exec(req.headers.range ?? "");
  const headers = { "content-type": type, "accept-ranges": "bytes", "cache-control": "private, max-age=3600" };
  if (m && (m[1] || m[2])) {
    let start = m[1] ? Number(m[1]) : size - Number(m[2]);
    let end = m[1] && m[2] ? Number(m[2]) : size - 1;
    start = Math.max(0, start);
    end = Math.min(end, size - 1);
    if (start > end) {
      res.writeHead(416, { "content-range": `bytes */${size}` });
      return res.end();
    }
    res.writeHead(206, { ...headers, "content-range": `bytes ${start}-${end}/${size}`, "content-length": end - start + 1 });
    // pipeline, not pipe: a seek aborts the request, and the file must be closed then (and a read error
    // mustn't go unhandled).
    return pipeline(createReadStream(file, { start, end }), res, () => {});
  }
  res.writeHead(200, { ...headers, "content-length": size });
  return pipeline(createReadStream(file), res, () => {});
}

function json(res, status, value) {
  res.writeHead(status, { "content-type": "application/json", "cache-control": "no-store" });
  res.end(JSON.stringify(value, jsonReplacer));
}

async function serveStatic(req, res, urlPath) {
  let rel;
  try {
    rel = urlPath === "/" ? "index.html" : decodeURIComponent(urlPath).replace(/^\/+/, "");
  } catch {
    throw httpError(400, "bad path");
  }
  const file = path.resolve(PUBLIC, rel);
  if (!file.startsWith(PUBLIC + path.sep)) throw httpError(403, "forbidden");
  let data, st;
  try {
    st = statSync(file);
    data = await readFile(file);
  } catch {
    throw httpError(404, "not found");
  }
  // Always revalidate (no-cache + ETag): without it the browser kept running an old player.js after an update.
  const etag = `"${st.size.toString(16)}-${Math.floor(st.mtimeMs).toString(16)}"`;
  const headers = { "content-type": MIME[path.extname(file)] ?? "application/octet-stream", "cache-control": "no-cache", etag };
  if (req.headers["if-none-match"] === etag) {
    res.writeHead(304, headers);
    return res.end();
  }
  res.writeHead(200, headers);
  res.end(data);
}

const server = http.createServer(async (req, res) => {
  let url, p = "?";
  try {
    try {
      url = new URL(req.url, "http://local"); // "//" and the like throw
    } catch {
      throw httpError(400, "bad request");
    }
    p = url.pathname;
    if (!sameOrigin(req)) throw httpError(403, "cross-origin request refused");

    if (p === "/api/auth" && req.method === "GET") {
      if (auth?.status !== "ok") countryFromIp(); // the sign-in page will want it: start asking now
      return json(res, 200, publicAuth());
    }
    if (p === "/api/geo" && req.method === "GET") return json(res, 200, { country: await countryFromIp() });
    if (p === "/api/update" && req.method === "GET") return json(res, 200, await updateInfo({ fresh: url.searchParams.get("fresh") === "1" }));
    if (p === "/api/auth/login" && req.method === "POST") return json(res, 200, await startLogin(await readJson(req)));
    if (p === "/api/auth/captcha" && req.method === "POST") {
      const { answer } = await readJson(req);
      return json(res, 200, await continueLogin((c) => c.solveCaptcha(String(answer ?? "").trim())));
    }
    if (p === "/api/auth/2fa" && req.method === "POST") {
      const { code } = await readJson(req);
      return json(res, 200, await continueLogin((c) => c.submitVerifyCode(String(code ?? "").trim())));
    }
    if (p === "/api/auth/logout" && req.method === "POST") {
      if (eufy) {
        await eufy.logout().catch(() => {});
        await eufy.disconnect().catch(() => {});
      }
      eufy = null;
      forgetAccount();
      auth = { status: "logged-out" };
      broadcast({ type: "auth", auth: publicAuth() }); // other tabs go back to sign-in too
      return json(res, 200, auth);
    }
    if (p === "/api/devices" && req.method === "GET") return json(res, 200, await listDevices({ fresh: url.searchParams.get("fresh") === "1" }));

    const desc = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/describe$/);
    if (desc && req.method === "GET") {
      const dev = await device(desc[1]);
      return json(res, 200, { describe: dev.describe(), properties: dev.getProperties() });
    }

    // Settings the page changes: POST {property, value}. Only the ones it uses (it once took any property or
    // any capability call, which a hostile page could have used to, say, unlock a door).
    const ctl = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/control$/);
    if (ctl && req.method === "POST") {
      const client = requireClient();
      const body = await readJson(req);
      if (!CONTROL_PROPERTIES.has(body.property)) throw httpError(400, "that setting can't be changed here");
      if (!/^(string|number|boolean)$/.test(typeof body.value)) throw httpError(400, "bad value");
      await client.setProperty(ctl[1], String(body.property), body.value);
      return json(res, 200, { ok: true });
    }

    // A device's own facts for its details page: the cloud record (flattened, secrets out) and params.
    const detM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/details$/);
    if (detM && req.method === "GET") {
      const client = requireClient();
      // Fresh: past both caches (the record would otherwise come from the minute-old list).
      const rec = url.searchParams.get("fresh") === "1" ? (await deviceList({ fresh: true })).find((d) => d.sn === detM[1]) : await deviceRecord(detM[1]);
      if (!rec) throw httpError(404, "no such device");
      const insp = await client.inspectDevice(detM[1]).catch(() => null);
      const params = (insp?.params ?? [])
        .filter((x) => !isSecret(x.name ?? "") && !isSecret(x.label ?? ""))
        .map((x) => ({ id: Number(x.paramType ?? x.id), name: x.name ?? x.label ?? null, value: paramText(x.value), updated: x.updateTime ?? x.update_time ?? null }))
        .sort((a, b) => a.id - b.id);
      return json(res, 200, {
        sn: detM[1], name: nameOverrides.get(detM[1])?.name ?? rec.name, model: rec.model, deviceClass: rec.deviceClass,
        stationSn: rec.stationSn ?? null, channel: rec.channel ?? rec.raw?.device_channel ?? null,
        record: flattenRecord(rec.raw ?? {}), params,
      });
    }

    // On/off (a card's switch): the SDK's "enabled" (1350/6250 on the S4, the 1035 frame on battery cameras).
    const powerM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/power$/);
    if (powerM && req.method === "POST") {
      const { on } = await readJson(req);
      if (typeof on !== "boolean") throw httpError(400, "on must be true or false");
      await requireClient().setProperty(powerM[1], "enabled", on);
      logger.info(`[control ${maskSn(powerM[1])}] switched ${on ? "on" : "off"}`);
      return json(res, 200, { ok: true, on });
    }

    // Camera settings (live view resolution, timed snapshots, motion detection; see cameraSettingSpecs). GET → this
    // model's, with their values; POST {key, value} → set one, answered once the HomeBase has accepted it.
    const setM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/settings$/);
    if (setM && req.method === "GET") return json(res, 200, { settings: await cameraSettings(setM[1]) });
    if (setM && req.method === "POST") {
      const { key, value } = await readJson(req);
      return json(res, 200, { ok: true, key: String(key ?? ""), value: await setCameraSetting(setM[1], String(key ?? ""), value) });
    }

    // Activity zones (lib/zones.mjs). GET → the camera's zone lists (?fresh=1 asks the HomeBase for its param table
    // again); PUT {lens, position, zones} → replace one list, answered with the lists once the HomeBase confirmed it.
    const zonesM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/zones$/);
    if (zonesM && req.method === "GET") return json(res, 200, (await zoneState(zonesM[1], { fresh: url.searchParams.get("fresh") === "1" })).zones);
    if (zonesM && req.method === "PUT") return json(res, 200, await setCameraZones(zonesM[1], await readJson(req)));

    // Rename a camera: SET_DEVICE_NAME (1217), the SDK's 261-byte body at signCode 8 on the station channel (255);
    // the HomeBase passes the name on to the cloud. Only from the user's rename on the camera page.
    const nameM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/name$/);
    if (nameM && req.method === "POST") {
      const name = String((await readJson(req)).name ?? "").trim();
      if (!name || Buffer.byteLength(name, "utf8") > 127) throw httpError(400, "the name must be 1–127 bytes");
      const client = requireClient();
      const rec = await deviceRecord(nameM[1]);
      if (rec.deviceClass !== "camera") throw httpError(400, "only cameras can be renamed here");
      const channel = await deviceChannel(nameM[1]);
      await client.p2p.replayLevel2Send(
        nameM[1], "rename",
        ({ session, accountId }) => session.sendRawLevel2Bytes(buildDeviceNameBody(channel, name, accountId), 255, 1217, 8),
        undefined, { commandId: 1217, channel: 255 },
      );
      nameOverrides.set(nameM[1], { name, at: Date.now() });
      recordCache.delete(nameM[1]);
      logger.info(`[control ${maskSn(nameM[1])}] renamed`);
      return json(res, 200, { ok: true, name });
    }

    // Pan/tilt/zoom. GET → what this camera offers + stored presets; POST {op, …} → act.
    const ptzM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/ptz$/);
    if (ptzM) {
      const ptz = (await device(ptzM[1])).ptz?.();
      if (!ptz) throw httpError(404, "this device has no pan/tilt");
      if (req.method === "GET") return json(res, 200, await ptzState(ptz, ptzM[1]));
      if (req.method === "POST") return json(res, 200, { ok: true, ...(await ptzAct(ptz, await readJson(req), ptzM[1])) });
    }
    const presetImg = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/ptz\/preset\/(\d+)\/image$/);
    if (presetImg && req.method === "GET") {
      const presets = (await device(presetImg[1])).ptz?.()?.preset();
      if (!presets?.image) throw httpError(404, "preset images not available");
      const img = await presets.image(Number(presetImg[2]), { timeoutMs: 8000 });
      if (!img?.data) throw httpError(404, "no image for this preset");
      res.writeHead(200, { "content-type": "image/jpeg", "cache-control": "no-store" });
      return res.end(Buffer.from(img.data, "base64"));
    }

    // Playback: a camera's event recordings for one day, and each recording as MP4 (Range-capable).
    const evM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/events$/);
    if (evM && req.method === "GET") {
      requireClient();
      const day = url.searchParams.get("date") ?? "";
      return json(res, 200, { date: day, events: await playback.events(evM[1], day) });
    }
    // Every camera's events for one day, newest first (one station read covers all its cameras).
    if (p === "/api/activity" && req.method === "GET") {
      const client = requireClient();
      const day = url.searchParams.get("date") ?? "";
      const cams = (await deviceList()).filter((d) => d.deviceClass === "camera" && d.stationSn);
      const lists = await Promise.allSettled(cams.map((d) => playback.events(d.sn, day)));
      const events = lists
        .flatMap((r, i) => (r.status === "fulfilled" ? r.value.map((e) => ({ sn: cams[i].sn, ...e })) : []))
        .sort((a, b) => b.start.localeCompare(a.start));
      return json(res, 200, { date: day, events });
    }
    // One event's picture (its folder's snapshort.jpg on the HomeBase); it never changes, so browsers may keep it.
    const evThumb = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/events\/(\d+)\/thumb$/);
    if (evThumb && req.method === "GET") {
      requireClient();
      const jpeg = await playback.eventThumb(evThumb[1], evThumb[2]);
      res.writeHead(200, { "content-type": "image/jpeg", "cache-control": "private, max-age=86400" });
      return res.end(jpeg);
    }
    // The newest day before ?before=YYYY-MM-DD with events (?sn= one camera, else all; ?type= person|vehicle|pet|motion).
    if (p === "/api/activity/last-day" && req.method === "GET") {
      const client = requireClient();
      const before = String(url.searchParams.get("before") ?? "").replace(/-/g, "");
      if (!/^\d{8}$/.test(before)) throw httpError(400, "before must be YYYY-MM-DD");
      const sn = url.searchParams.get("sn") || null;
      const type = url.searchParams.get("type") || null;
      const cams = (await deviceList()).filter((d) => d.deviceClass === "camera" && d.stationSn && (!sn || d.sn === sn));
      const stations = [...new Set(cams.map((d) => d.stationSn))];
      const days = await Promise.all(stations.map((st) => playback.lastEventDay(st, cams.filter((d) => d.stationSn === st).map((d) => d.sn), before, type).catch((e) => (logger.warn("[playback] last-day:", errMsg(e)), null))));
      return json(res, 200, { day: days.filter(Boolean).sort().at(-1) ?? null });
    }
    const clipM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/events\/(\d+)\/video$/);
    if (clipM && req.method === "GET") {
      requireClient();
      return serveFile(req, res, await playback.clip(clipM[1], clipM[2]), "video/mp4");
    }

    // 24/7 footage: which ranges exist between two unix-second times (?from=&to=).
    const contM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/continuous$/);
    if (contM && req.method === "GET") {
      const from = Math.floor(Number(url.searchParams.get("from")));
      const to = Math.floor(Number(url.searchParams.get("to")));
      if (!(from > 1e9 && to > from && to - from <= 7 * 86400)) throw httpError(400, "from/to must be unix seconds, at most 7 days apart");
      const rec = await deviceRecord(contM[1]);
      const ranges = await continuousRanges(requireClient(), rec, await deviceChannel(contM[1]), from, to);
      return json(res, 200, { from, to, ranges });
    }

    // The picture of the camera's latest event, as the eufy app's device list shows it.
    const thumbM = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/thumb$/);
    if (thumbM && req.method === "GET") {
      const { jpeg, at } = await playback.latestThumb(thumbM[1]);
      res.writeHead(200, { "content-type": "image/jpeg", "cache-control": "no-store", ...(at ? { "x-event-time": at } : {}) });
      return res.end(jpeg);
    }

    const snap = p.match(/^\/api\/devices\/([A-Za-z0-9_-]+)\/snapshot$/);
    if (snap && req.method === "GET") {
      const jpeg = await snapshot(snap[1], url.searchParams.get("live") === "1");
      res.writeHead(200, { "content-type": "image/jpeg", "cache-control": "no-store" });
      return res.end(jpeg);
    }

    if (p.startsWith("/api/")) throw httpError(404, "unknown endpoint");
    if (req.method !== "GET") throw httpError(405, "method not allowed");
    return await serveStatic(req, res, p);
  } catch (e) {
    // The token was rejected (expired, or another client signed in as the same device): show the login
    // form instead of reporting "ok" while every call fails.
    if (e?.name === "SessionExpiredError" && auth.status === "ok") {
      auth = { status: "logged-out", error: `session expired: ${errMsg(e)}` };
      broadcast({ type: "auth", auth: publicAuth() });
    }
    const status = e.status ?? 500;
    if (status >= 500) logger.error(`[http] ${req.method} ${maskPath(p)}:`, errMsg(e));
    if (!res.headersSent) json(res, status, { error: errMsg(e), name: e?.name });
    else res.end();
  }
});

// ---------------------------------------------------------------------------------------------
// WebSockets: /ws/events (broadcast), /ws/live?sn=… (one stream per socket), /ws/playback?sn=&t= (24/7),
// /ws/underway?sn=&at=&path= (a recording still being written)
// ---------------------------------------------------------------------------------------------

const wss = new WebSocketServer({ noServer: true, maxPayload: 64 * 1024 });
const eventSockets = new Set();
// A page that went away without closing (a sleeping laptop, a dropped Wi-Fi) leaves its socket "open", and a live
// stream behind it: ping every 30 s, and drop a socket that didn't answer the last one.
setInterval(() => {
  for (const ws of wss.clients) {
    if (ws.isAlive === false) {
      ws.terminate();
      continue;
    }
    ws.isAlive = false;
    try {
      ws.ping();
    } catch {}
  }
}, 30_000).unref();

server.on("upgrade", (req, socket, head) => {
  let url;
  try {
    url = new URL(req.url, "http://local");
  } catch {
    socket.destroy();
    return;
  }
  if (!sameOrigin(req) || !["/ws/events", "/ws/live", "/ws/playback", "/ws/underway"].includes(url.pathname)) {
    socket.destroy();
    return;
  }
  wss.handleUpgrade(req, socket, head, (ws) => {
    // (A bad or oversized frame from the page closes its socket; without a listener it's an uncaught exception.)
    ws.on("error", () => {});
    ws.isAlive = true;
    ws.on("pong", () => (ws.isAlive = true));
    if (url.pathname === "/ws/events") {
      eventSockets.add(ws);
      ws.on("close", () => eventSockets.delete(ws));
      send(ws, { type: "auth", auth: publicAuth() });
      if (pushUp !== null) send(ws, { type: "push", up: pushUp });
      return;
    }
    const sn = url.searchParams.get("sn") ?? "";
    if (url.pathname === "/ws/underway") {
      // A notification's recording, still being written (the HomeBase lists it only once it ends): see lib/underway.mjs.
      const at = Math.floor(Number(url.searchParams.get("at")));
      const tag = `[under way ${maskSn(sn)}]`;
      const run = async () => {
        if (!(at > 1e9 && at < Date.now() / 1000 + 60)) throw new Error("at must be a past unix-second time");
        await streamUnderWay({ client: requireClient(), playback, sn, path: url.searchParams.get("path"), atSec: at, ws, message: frameMessage, send, log: libLogger, tag });
      };
      run().catch((e) => {
        logger.warn(tag, errMsg(e));
        send(ws, { type: "error", error: errMsg(e) });
        ws.close();
      });
      return;
    }
    if (url.pathname === "/ws/playback") {
      const t = Math.floor(Number(url.searchParams.get("t")));
      // The page can send a seek / hold the moment the socket opens, before the stream below is ready to
      // listen (it waits on the device list and the P2P connection): keep those and hand them over.
      const early = [];
      const keep = (m) => early.push(m);
      ws.on("message", keep);
      const takeEarly = () => {
        ws.off("message", keep);
        return early.splice(0);
      };
      const run = async () => {
        if (!(t > 1e9 && t < Date.now() / 1000 + 60)) throw new Error("t must be a past unix-second time");
        const rec = await deviceRecord(sn);
        const channel = await deviceChannel(sn);
        await streamContinuous({ client: requireClient(), rec, channel, beginSec: t, ws, message: frameMessage, send, log: libLogger, speed: Number(url.searchParams.get("speed")) || 1, audio: url.searchParams.get("audio") === "1", takeEarly });
      };
      run().catch((e) => {
        logger.warn(`[24/7 ${maskSn(sn)}]`, errMsg(e));
        send(ws, { type: "error", error: errMsg(e) });
        ws.close();
      });
      return;
    }
    // S4 lens: both | wide | ptz | pip (wide main) | pipptz (PTZ main); other cameras ignore it.
    const lens = LENSES.includes(url.searchParams.get("lens")) ? url.searchParams.get("lens") : "both";
    const run =
      url.searchParams.get("mode") === "frames"
        ? streamFrames(ws, sn, { lens })
        : streamLive(ws, sn, {
            rawInit: url.searchParams.get("raw") === "1",
            keepAudio: url.searchParams.get("audio") === "1",
            lens,
          });
    run.catch((e) => {
      logger.warn(`[live ${maskSn(sn)}]`, errMsg(e));
      send(ws, { type: "error", error: errMsg(e), name: e?.name, stage: e?.stage, reason: e?.reason });
      ws.close();
    });
  });
});

function send(ws, msg) {
  if (ws.readyState === ws.OPEN) ws.send(JSON.stringify(msg, jsonReplacer));
}

function broadcast(msg) {
  for (const ws of eventSockets) send(ws, msg);
}

/** Keep event payloads JSON-safe: summarise binary blobs, stringify bigints. */
function jsonReplacer(_key, value) {
  if (typeof value === "bigint") return value.toString();
  if (value && value.type === "Buffer" && Array.isArray(value.data)) return `[${value.data.length} bytes]`;
  if (value instanceof Uint8Array) return `[${value.length} bytes]`;
  return value;
}

// ---------------------------------------------------------------------------------------------

// Can't listen (the port's taken…): say so and exit, rather than sit there running for nobody.
server.on("error", (e) => {
  console.error(`can't serve on ${HOST}:${PORT}: ${errMsg(e)}`);
  process.exit(1);
});
server.listen(PORT, HOST, () => {
  console.log(`eufyx running at http://${HOST === "0.0.0.0" ? "localhost" : HOST}:${PORT}`);
  if (HOST !== "127.0.0.1" && HOST !== "localhost") {
    console.warn("WARNING: listening beyond localhost with no authentication — anyone on your network can view your cameras.");
  }
});

if (process.env.EUFY_EMAIL && process.env.EUFY_PASSWORD) {
  startLogin({
    email: process.env.EUFY_EMAIL,
    password: process.env.EUFY_PASSWORD,
    country: process.env.EUFY_COUNTRY,
  })
    .then((a) => console.log(`login: ${a.status}${a.status === "ok" ? "" : " — finish it in the web page"}`))
    .catch((e) => console.error("login failed:", errMsg(e)));
} else {
  resumeSession().catch((e) => console.error("could not resume session:", errMsg(e)));
}

async function shutdown() {
  console.log("shutting down…");
  await eufy?.disconnect().catch(() => {});
  process.exit(0);
}
// Backstop: one bad callback shouldn't take every viewer's video down with it.
process.on("uncaughtException", (e) => logger.error("[uncaught]", e?.stack ?? errMsg(e)));
process.on("unhandledRejection", (e) => logger.error("[unhandled]", e?.stack ?? errMsg(e)));
process.on("SIGINT", shutdown);
process.on("SIGTERM", shutdown);
