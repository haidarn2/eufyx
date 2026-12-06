// The S4 (T8172) lens at the stream level: ask the camera for one lens, picture-in-picture or both, instead of
// always cropping the stacked picture (research/probes-2.md §1, measured 2026-12-06).
//
// The live start for a HomeBase camera is 1350/1003 `{ClientOS, accountId, camera_type:0, entrytype:0, key,
// streamtype:2, ...payload}`; the SDK sends it with an empty `payload` (P2PSession.startLiveMedia →
// sendMediaPayloadLevel2). The S4 honours these extra fields:
//   wide    camera_type:0, stitch_mode:1, chn_list:[{sensor:0, cameraType:0}]          → 1280×720 wide lens
//   ptz     camera_type:1, stitch_mode:1, chn_list:[{sensor:1, cameraType:1}]          → 1280×720 PTZ lens
//   pip     stitch_mode:7, station_video_type:2, chn_list:[], pip_cord:{650,650,1000,1000} → wide, PTZ inset
//   pipptz  stitch_mode:7, station_video_type:0, chn_list:[]                           → PTZ, wide inset top-left
//   both    no two-lens start works on this firmware: start, then after the first video frame send
//           1350/6202 {camera_id:0, channel_id, msgType:16} (mValue3 0) on the same session → stacked 1280×1440
//           within ~0.35 s (often 2688×3040 keyframes for ~2 s first). It lasts for that stream only.
// The camera's lens choice is sticky across starts, so an S4 start must always say which one it wants.
//
// Hook: P2PSession.prototype.sendMediaPayloadLevel2 (merges the fields into a start on a channel with a lens
// entry, records the session for an in-place switch, arms the 6202) and stopLiveMedia (forgets it). The SDK shares
// one live stream per camera across viewers, so the lens is per camera: the last choice wins for everyone.

import { P2PSession } from "@mega-yfue/eufy-sdk";

export const LENSES = ["both", "wide", "ptz", "pip", "pipptz"];
const CMD_START = 1003;
const CMD_VIDEO = 1300;
const CMD_SWITCH = 6202;

/** Model prefixes whose live start takes lens fields. */
export const isLensCamera = (rec) => /^T8172/i.test(String(rec?.model ?? ""));

export function lensFields(lens) {
  switch (lens) {
    case "wide":
      return { camera_type: 0, stitch_mode: 1, chn_list: [{ sensor: 0, cameraType: 0 }] };
    case "ptz":
      return { camera_type: 1, stitch_mode: 1, chn_list: [{ sensor: 1, cameraType: 1 }] };
    case "pip":
      return { stitch_mode: 7, station_video_type: 2, chn_list: [], pip_cord: { x1: 650, y1: 650, x2: 1000, y2: 1000 } };
    case "pipptz":
      return { stitch_mode: 7, station_video_type: 0, chn_list: [] };
    default:
      return {};
  }
}

const wanted = new Map(); // "stationSn:channel" → lens
const started = new Map(); // "stationSn:channel" → {session, accountId}: the latest start, for an in-place switch
const keyOf = (stationSn, channel) => `${stationSn}:${Number(channel)}`;
const stationOf = (session) => session?.cfg?.stationSn ?? "";
const channelOf = (rec) => Number(rec.channel ?? rec.raw?.device_channel);

let log = { info() {}, warn() {} };

/** Per session: channel → {accountId, notBefore} waiting for a video frame to send the 6202; channel → last video ms. */
function stateOf(session) {
  if (!session.__lens) {
    const st = (session.__lens = { armed: new Map(), lastVideo: new Map() });
    session.on("data", (f) => {
      if (f?.commandId !== CMD_VIDEO) return;
      const now = Date.now();
      st.lastVideo.set(f.channel, now);
      const a = st.armed.get(f.channel);
      if (!a || now < a.notBefore) return;
      st.armed.delete(f.channel);
      sendSwitch(session, f.channel, a.accountId);
    });
  }
  return session.__lens;
}

/** 1350/6202 {camera_id:0}: both lenses, on the session carrying the stream. */
function sendSwitch(session, channel, accountId) {
  const ok = session.sendControlLevel2(CMD_SWITCH, channel, accountId, { camera_id: 0, channel_id: channel, msgType: 16 }, 0);
  log.info?.(`[lens ch${channel}] both lenses (6202) ${ok ? "sent" : "NOT sent (no level-2 key)"}`);
  return ok;
}

let installed = false;

/** Install the start hook (once). */
export function installLensHook(logger) {
  if (logger) log = logger;
  if (installed) return;
  installed = true;
  const proto = P2PSession.prototype;
  const send = proto.sendMediaPayloadLevel2;
  const stop = proto.stopLiveMedia;
  if (typeof send !== "function" || typeof stop !== "function") {
    log.warn?.("[lens] this SDK has no sendMediaPayloadLevel2/stopLiveMedia: S4 lens choice disabled");
    return;
  }
  proto.sendMediaPayloadLevel2 = function (subCmd, channel, accountId, payload, key) {
    if (subCmd === CMD_START) {
      const k = keyOf(stationOf(this), channel);
      const lens = wanted.get(k);
      if (lens) {
        payload = { ...(payload ?? {}), ...lensFields(lens) };
        started.set(k, { session: this, accountId });
        const st = stateOf(this);
        if (lens === "both") {
          // The 6202 goes after the first frame this start brings. With frames already flowing (a re-sent start), give
          // the camera a moment to take the start first, or the switch could land before it and be undone.
          const flowing = Date.now() - (st.lastVideo.get(Number(channel)) ?? 0) < 1000;
          st.armed.set(Number(channel), { accountId, notBefore: flowing ? Date.now() + 500 : 0 });
        } else st.armed.delete(Number(channel));
      }
    }
    return send.call(this, subCmd, channel, accountId, payload, key);
  };
  proto.stopLiveMedia = function (channel, accountId, attached) {
    const k = keyOf(stationOf(this), channel ?? 0);
    if (started.get(k)?.session === this) started.delete(k);
    this.__lens?.armed.delete(Number(channel));
    return stop.call(this, channel, accountId, attached);
  };
}

/** The lens a camera's streams are started with (S4 only; others: null). */
export function lensOf(rec) {
  return isLensCamera(rec) ? wanted.get(keyOf(rec.stationSn, channelOf(rec))) ?? "both" : null;
}

/**
 * Choose the lens for an S4's live stream. Before it starts: the start carries it. While it runs (the SDK's shared
 * stream, maybe lingering after the last viewer): switched in place on its session, a new start with the new fields
 * (first frame ~0.2–0.3 s) or, for both lenses, the 6202 alone. Returns "unchanged" | "set" | "switched".
 */
export function applyLens(rec, lens) {
  if (!isLensCamera(rec)) return "unchanged";
  if (!LENSES.includes(lens)) lens = "both";
  const k = keyOf(rec.stationSn, channelOf(rec));
  const prev = wanted.get(k);
  wanted.set(k, lens);
  if (prev === lens) return "unchanged";
  const s = started.get(k);
  if (!s || !s.session.isConnected) return "set";
  const ch = channelOf(rec);
  log.info?.(`[lens ch${ch}] ${prev ?? "default"} → ${lens} on the running stream`);
  if (lens === "both") {
    stateOf(s.session).armed.delete(ch);
    sendSwitch(s.session, ch, s.accountId);
  } else s.session.startLiveMedia(ch, s.accountId, true);
  return "switched";
}
