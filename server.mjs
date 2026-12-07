// eufyx (eufy-fix) — a small self-hosted server that talks to eufy through @mega-yfue/eufy-sdk and serves
// a web UI. The browser never talks to eufy directly: this process holds the session, keeps the
// HomeBase P2P connection warm, and relays live video as fragmented MP4 over a WebSocket.

import http from "node:http";
import path from "node:path";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { readFileSync, writeFileSync, existsSync, statSync, createReadStream } from "node:fs";
import { pipeline } from "node:stream";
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
import { installLensHook, applyLens, lensOf, isLensCamera, LENSES } from "./lib/lens.mjs";

const ROOT = import.meta.dirname;
const PUBLIC = path.join(ROOT, "public");
const SESSION_FILE = path.join(ROOT, ".eufy-session.json");
const ACCOUNT_FILE = path.join(ROOT, ".eufy-account.json"); // just the email, for display after a restart
const PTZ_STATE_FILE = path.join(ROOT, ".eufy-ptz-state.json"); // last tracking/linkage values set from here
const HOST = process.env.HOST || "127.0.0.1";
const PORT = Number(process.env.PORT || 8080);
const logger = new ConsoleLogger(process.env.EUFY_LOG || "warn");
/** A serial for a log line: its model prefix and last two characters (and nothing a request could smuggle in). */
const maskSn = (sn) => {
  const s = String(sn ?? "").replace(/[^0-9A-Za-z]/g, "");
  return s.length > 7 ? `${s.slice(0, 5)}…${s.slice(-2)}` : "…";
};
/** A request path for a log line, serials masked. */
const maskPath = (p) => String(p).replace(/[0-9A-Za-z]{12,}/g, maskSn);
// Event recordings played back from the HomeBase, cached as MP4 here (camera footage: keep it local).
const playback = new Playback(() => requireClient(), path.join(ROOT, ".playback-cache"), console, {
  stationOf: async (sn) => (await deviceRecord(sn)).stationSn,
});
// The S4's live start names its lens (see lib/lens.mjs): without it the camera keeps whichever lens it was last
// asked for, and every view here expects both.
installLensHook(console);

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

async function listDevices() {
  const client = requireClient();
  const list = await client.getDevices();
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

// Device records change rarely (name, channel, station); keep them a minute so a playback start or
// a seek doesn't wait on a cloud round trip.
const recordCache = new Map(); // sn → {rec, at}
let listCache = null; // {list, at, client}
let listLoad = null; // {job, client}: the cloud list in flight, shared by everyone who asks meanwhile
/** The account's device records, from the cloud at most once a minute (a list is 1 + one-per-house POSTs). */
async function deviceList() {
  const client = requireClient();
  if (listCache?.client === client && Date.now() - listCache.at < 60_000) return listCache.list;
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
async function deviceRecord(sn) {
  const hit = recordCache.get(sn);
  if (hit && Date.now() - hit.at < 60_000) return hit.rec;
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
    if (frag.data.length) ws.send(videoTrackId === null ? frag.data : videoOnlyFragment(frag.data, videoTrackId));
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

    if (p === "/api/auth" && req.method === "GET") return json(res, 200, publicAuth());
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
    if (p === "/api/devices" && req.method === "GET") return json(res, 200, await listDevices());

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
      if (url.searchParams.get("fresh") === "1") recordCache.delete(detM[1]);
      const rec = await deviceRecord(detM[1]);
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
      logger.info(`[control ${powerM[1].slice(-4)}] switched ${on ? "on" : "off"}`);
      return json(res, 200, { ok: true, on });
    }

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
      logger.info(`[control ${nameM[1].slice(-4)}] renamed`);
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
// WebSockets: /ws/events (broadcast), /ws/live?sn=… (one stream per socket), /ws/playback?sn=&t= (24/7)
// ---------------------------------------------------------------------------------------------

const wss = new WebSocketServer({ noServer: true, maxPayload: 64 * 1024 });
const eventSockets = new Set();

server.on("upgrade", (req, socket, head) => {
  let url;
  try {
    url = new URL(req.url, "http://local");
  } catch {
    socket.destroy();
    return;
  }
  if (!sameOrigin(req) || !["/ws/events", "/ws/live", "/ws/playback"].includes(url.pathname)) {
    socket.destroy();
    return;
  }
  wss.handleUpgrade(req, socket, head, (ws) => {
    // (A bad or oversized frame from the page closes its socket; without a listener it's an uncaught exception.)
    ws.on("error", () => {});
    if (url.pathname === "/ws/events") {
      eventSockets.add(ws);
      ws.on("close", () => eventSockets.delete(ws));
      send(ws, { type: "auth", auth: publicAuth() });
      if (pushUp !== null) send(ws, { type: "push", up: pushUp });
      return;
    }
    const sn = url.searchParams.get("sn") ?? "";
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
        await streamContinuous({ client: requireClient(), rec, channel, beginSec: t, ws, message: frameMessage, send, log: console, speed: Number(url.searchParams.get("speed")) || 1, audio: url.searchParams.get("audio") === "1", takeEarly });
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
