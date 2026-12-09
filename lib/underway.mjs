// A recording still being written (a notification's event, before the HomeBase lists it), streamed from its start
// and followed until it ends. The same approach as the Android app (EventPlayback.openUnderWay); measurements in
// research/homebase-capabilities.md §13.
//
// Measured on a HomeBase 3 (2026-12-08): the station lists an event only once it has finished, but its file exists
// from the first second, and CMD_DOWNLOAD_VIDEO (1024) of it sends what has been written so far (from the start) and
// then its finish frame (1304), ~2 s after the writes pause. Asked in the file's first second it is still empty:
// accepted, but nothing is sent and no finish frame comes. So each round downloads the file again and passes on only
// frames newer than the last one passed on (the stamps are the recording's own, the same in every round, and the
// frames after it continue the same stream for the decoder).
//
// The file is the one the push names (`file_path`), else found by asking for the file of each second from `atSec` + 2
// back to `atSec` − 45, newest first: `<drive>/CameraNN/yyyyMM/<start>/<start>.zxvideo` (NN = the camera's channel,
// the drive taken from a listed recording); −111 answers a missing one in ~15 ms.
//
// Frames go to the page in the frames-mode format, released on the recording's clock like 24/7 playback (bytes 8..15
// carry the recorded time). Socket messages from the page: {type:"pause"|"resume"} (seek / speed are ignored). To the
// page: {type:"config"}, {type:"ended"}, {type:"error", error, code:"none"} when no recording is under way.

import { AccessUnitAssembler, parseVideoFrameHeader } from "@mega-yfue/eufy-sdk";
import { PATH_RE } from "./playback.mjs";

const CMD_DOWNLOAD_VIDEO = 1024;
const CMD_DOWNLOAD_CANCEL = 1051;
const CMD_DOWNLOAD_FINISH = 1304;
const CMD_VIDEO = 1300;
const CMD_AUDIO = 1301;
const RECORDING_DATA_TYPE = 3;
const MISSING = -111;
const CHUNK_BYTES = 400_000; // a HomeBase 3 recording splits a unit above this across frames
const FOLLOW_EVERY_MS = 1_000; // the next round this long after the last ended
const FOLLOW_FIRST_FRAME_MS = 2_500; // a round of a file still empty never finishes: let go after this
const FOLLOW_QUIET_MS = 8_000; // no new frames for this long: the recording has ended
const FOLLOW_MAX_MS = 15 * 60_000;
const FIRST_FRAME_WAIT_MS = 20_000;
const IDLE_END_MS = 15_000;
const LATE_MS = 250; // a frame this late (it came in a later round) restarts the clock from itself: no burst
const CANCEL_QUIET_MS = 150;
const CANCEL_UNSTARTED_MS = 700;
const CANCEL_MAX_MS = 1_500;
const SEND_HIGH = 4 * 1024 * 1024; // unsent bytes to the page above this: hold frames back until it catches up

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** yyyyMMddHHmmss of unix second `sec` (the HomeBase names files in its own wall-clock time, the same house's). */
function stampOf(sec) {
  const d = new Date(sec * 1000);
  const p = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
}

function cameraFolder(path) {
  const m = /\/Camera(\d+)\//.exec(path);
  return m ? Number(m[1]) : null;
}

/**
 * Stop the transfer under way: CMD_DOWNLOAD_CANCEL as an int + account id on the camera's channel (the eufy app's
 * `stop_download_event_stream`). Media stops ~40 ms later and no finish frame follows. Resolves once the channel has
 * been quiet a moment; asked before the first frame, the station may still be opening the file, so if frames start
 * after all it is cancelled once more.
 */
async function cancel(session, channel, accountId, st = { received: false, lastFrame: 0 }) {
  const send = () => {
    try {
      session.sendIntStringCommand(CMD_DOWNLOAD_CANCEL, channel, 0, accountId, channel);
    } catch {}
  };
  const startedBefore = st.received;
  send();
  let sentAt = Date.now();
  const since = sentAt;
  let again = false;
  while (!session.isClosed) {
    await sleep(25);
    const now = Date.now();
    if (now - since > CANCEL_MAX_MS) break;
    if (!st.received) {
      if (now - since >= (startedBefore ? CANCEL_QUIET_MS : CANCEL_UNSTARTED_MS)) break;
      continue;
    }
    if (st.lastFrame > sentAt + 100 && !again) {
      again = true;
      send();
      sentAt = now;
      continue;
    }
    if (now - Math.max(st.lastFrame, sentAt) >= CANCEL_QUIET_MS) break;
  }
}

/** The newest file that exists among the seconds around `atSec` in `folder`, or null. */
async function sweep(session, channel, accountId, folder, atSec, log) {
  let answer = null;
  const onData = (f) => {
    if (f.commandId === CMD_DOWNLOAD_VIDEO && f.channel === channel && f.dataType === 0 && f.data?.length >= 4) answer?.(f.data.readInt32LE(0));
  };
  const t0 = Date.now();
  session.on("data", onData);
  try {
    for (let sec = atSec + 2; sec >= atSec - 45; sec--) {
      const s = stampOf(sec);
      const p = `${folder}/${s.slice(0, 6)}/${s}/${s}.zxvideo`;
      const code = await new Promise((resolve) => {
        const timer = setTimeout(() => resolve(null), 1_500);
        answer = (c) => {
          clearTimeout(timer);
          resolve(c);
        };
        try {
          session.sendStringPairCommand(CMD_DOWNLOAD_VIDEO, p, accountId, channel);
        } catch (e) {
          clearTimeout(timer);
          resolve(null);
        }
      });
      answer = null;
      if (code === MISSING) continue;
      // Found (0), or no answer (the station busy with it): either way stop the transfer it may have begun.
      await cancel(session, channel, accountId);
      if (code === 0) {
        log(`under way: ${s} found in ${Date.now() - t0} ms`);
        return p;
      }
      log(`${s}: ${code ?? "no answer"}`);
      return null;
    }
  } finally {
    session.off("data", onData);
  }
  log(`nothing under way around ${stampOf(atSec)}`);
  return null;
}

/** Annex-B NAL units of `au`: [{at, type}] with `at` the start code's offset. */
function nals(au, h265) {
  const out = [];
  for (let i = 0; i + 3 < au.length; i++) {
    if (au[i] === 0 && au[i + 1] === 0 && (au[i + 2] === 1 || (au[i + 2] === 0 && au[i + 3] === 1))) {
      const head = i + (au[i + 2] === 1 ? 3 : 4);
      if (head < au.length) out.push({ at: i, type: h265 ? (au[head] >> 1) & 0x3f : au[head] & 0x1f });
      i = head;
    }
  }
  return out;
}

/** The parameter sets (VPS/SPS/PPS) at the head of a keyframe, or null when it has none. */
function paramSets(au, h265) {
  const list = nals(au, h265);
  const isParam = (t) => (h265 ? t >= 32 && t <= 34 : t === 7 || t === 8);
  const k = list.findIndex((n) => !isParam(n.type));
  if (k === 0 || !list.length) return null;
  return au.subarray(0, k < 0 ? au.length : list[k].at);
}

function sniffCodec(au) {
  for (let i = 0; i + 4 < au.length && i < 4096; i++) {
    if (au[i] === 0 && au[i + 1] === 0 && au[i + 2] === 1 && au[i + 3] === 0x40) return "h265";
  }
  return "h264";
}

/**
 * One download of `path`: `onVideo(unit, stamp)` / `onAudio(adts)` per frame, until its finish frame, `stop()` turns
 * true (then cancelled), or it fails. Resolves {error, video}.
 */
function downloadRound({ session, channel, accountId, path, onVideo, onAudio, stop }) {
  return new Promise((resolve) => {
    const t0 = Date.now();
    const st = { received: false, lastFrame: t0 };
    let video = 0;
    let finished = false;
    let error = null;
    let ended = false;
    const assembler = new AccessUnitAssembler(undefined, CHUNK_BYTES);
    const onData = (f) => {
      if (finished) return;
      if (f.commandId === CMD_DOWNLOAD_VIDEO) {
        if (f.channel === channel && f.dataType === 0 && !st.received && f.data?.length >= 4 && f.data.readInt32LE(0) === MISSING) {
          error = Object.assign(new Error("the station holds no recording at that path"), { code: "none" });
          finished = true;
        }
        return;
      }
      if (f.commandId === CMD_DOWNLOAD_FINISH) {
        if (f.channel === channel || f.channel === 255) finished = true;
        return;
      }
      if (f.channel !== channel || f.dataType !== RECORDING_DATA_TYPE) return;
      if (f.commandId !== CMD_VIDEO && f.commandId !== CMD_AUDIO) return;
      st.received = true;
      st.lastFrame = Date.now();
      if (stop()) return;
      const raw = f.raw;
      if (f.commandId === CMD_VIDEO) {
        if (raw.length < 22) return;
        const stamp = raw.readUIntLE(14, 6);
        const units = assembler.push(raw, (p) => {
          const h = parseVideoFrameHeader(p);
          const end = 22 + (h?.payloadLength ?? 0);
          return h && p.length >= end ? p.subarray(22, end) : undefined;
        });
        for (const u of units) {
          video++;
          onVideo(u, stamp);
        }
      } else if (raw.length > 16 && raw[5] === 0) onAudio(Buffer.from(raw.subarray(16))); // AAC-LC only
    };
    const finish = () => {
      if (ended) return;
      ended = true;
      clearInterval(tick);
      session.off("data", onData);
      session.off("close", onClose);
      resolve({ error, video, ms: Date.now() - t0 });
    };
    const onClose = () => {
      error ??= new Error("the connection to the HomeBase dropped");
      finished = true;
    };
    const tick = setInterval(() => {
      if (ended) return;
      if (finished) return finish();
      if (stop()) {
        finished = true;
        clearInterval(tick);
        cancel(session, channel, accountId, st).finally(finish);
        return;
      }
      const now = Date.now();
      if (!st.received && now - t0 > FIRST_FRAME_WAIT_MS) {
        error = new Error(`the station sent nothing within ${FIRST_FRAME_WAIT_MS} ms`);
        finish();
      } else if (st.received && now - st.lastFrame > IDLE_END_MS) {
        error = new Error("the recording transfer went quiet before its finish frame");
        finish();
      }
    }, 40);
    session.on("data", onData);
    session.on("close", onClose);
    try {
      session.sendStringPairCommand(CMD_DOWNLOAD_VIDEO, path, accountId, channel);
    } catch (e) {
      error = e;
      finish();
    }
  });
}

/**
 * Stream the recording under way on camera `sn` (the event that happened around unix second `atSec`) to `ws`.
 * `playback` is the server's Playback (its per-station queue and day reads); `message` / `send` as for 24/7.
 */
export async function streamUnderWay({ client, playback, sn, path: path0, atSec, ws, message, send, log, tag }) {
  const stationSn = await playback.station(sn);
  const { session, channel, accountId } = await client.p2p.resolveSession(sn);
  if (ws.readyState !== ws.OPEN) return;
  const say = (m) => log.info?.(`${tag} ${m}`);
  let closed = false;
  ws.on("close", () => (closed = true));

  // Released on the recording's own clock: {ts, video, key, codec, width, height, out}.
  let queue = [];
  let anchor = null;
  let paused = false;
  let lastConfig = "";
  const emit = (it) => {
    if (ws.readyState !== ws.OPEN) return;
    if (it.video) {
      if (it.key) {
        const cfg = `${it.codec}/${it.width}x${it.height}`;
        if (cfg !== lastConfig) {
          lastConfig = cfg;
          send(ws, { type: "config", codec: it.codec, width: it.width, height: it.height });
        }
      } else if (!lastConfig) return;
      it.out.writeUInt32BE(Date.now() >>> 0, 4); // the page paces frames by release time
    }
    ws.send(it.out);
  };
  const tick = setInterval(() => {
    const now = Date.now();
    while (queue.length && !paused && !closed) {
      if (ws.bufferedAmount > SEND_HIGH) break; // the page can't keep up: hold them here (the late reset avoids a burst)
      const it = queue[0];
      if (!anchor) anchor = { wall: now, ts: it.ts };
      let due = anchor.wall + (it.ts - anchor.ts);
      // Came late (a later round, a hiccup): carry on from here at the recorded pace, rather than racing through.
      if (now - due > LATE_MS) {
        anchor = { wall: now, ts: it.ts };
        due = now;
      }
      if (due > now) break;
      queue.shift();
      emit(it);
    }
  }, 8);
  ws.on("message", (m) => {
    let j;
    try {
      j = JSON.parse(String(m));
    } catch {
      return;
    }
    if (j?.type === "pause") paused = true;
    else if (j?.type === "resume") {
      paused = false;
      anchor = null;
    }
  });

  try {
    let path = typeof path0 === "string" && PATH_RE.test(path0) && cameraFolder(path0) === channel ? path0 : null;
    if (!path) {
      // The drive: from a listed recording of this camera (else any of the station's), that day or the one before.
      const day = new Date(atSec * 1000);
      const ymd = (d) => stampOf(Math.floor(d.getTime() / 1000)).slice(0, 8);
      const rows = [];
      for (const d of [day, new Date(day.getTime() - 86_400_000)]) {
        try {
          rows.push(...(await playback.stationDay(stationSn, ymd(d))).rows);
        } catch {}
      }
      const paths = rows.filter((r) => PATH_RE.test(r.storage_path ?? ""));
      const sample = (paths.find((r) => r.device_sn === sn) ?? paths[0])?.storage_path;
      if (sample && !closed) {
        const folder = `${sample.slice(0, sample.indexOf("/Camera"))}/Camera${String(channel).padStart(2, "0")}`;
        path = await playback.queue(stationSn, () => (closed ? null : sweep(session, channel, accountId, folder, atSec, say)));
      }
    }
    if (closed) return;
    if (!path) {
      send(ws, { type: "error", error: "No recording is under way.", code: "none" });
      return ws.close();
    }
    say(`following ${path.slice(path.lastIndexOf("/") + 1)}`);

    let lastTs = -Infinity;
    let codec = "h264";
    let params = null;
    let sent = 0;
    const t0 = Date.now();
    let lastNewAt = t0;
    let rounds = 0;
    let lastError = null;
    while (!closed) {
      rounds++;
      let passed = false;
      let any = false;
      let fresh = 0;
      let start = 0; // when this round's turn on the station came (the wait in its queue isn't the file's silence)
      const r = await playback.queue(stationSn, () =>
        closed
          ? { error: null, video: 0 }
          : downloadRound({
              session,
              channel,
              accountId,
              path,
              stop: () => closed || (!any && Date.now() - (start ||= Date.now()) > FOLLOW_FIRST_FRAME_MS),
              onVideo: (u, ts) => {
                any = true;
                if (ts <= lastTs) return;
                let data = u.data;
                if (u.keyframe) {
                  codec = sniffCodec(data);
                  const found = paramSets(data, codec === "h265");
                  if (found) params = Buffer.from(found);
                  else if (params) data = Buffer.concat([params, data]);
                } else if (!params) return; // nothing decodable before the first keyframe
                passed = true;
                lastTs = ts;
                fresh++;
                const item = { ts, video: true, key: u.keyframe, out: message(1, u.keyframe ? 1 : 0, 0, 0, data, ts) };
                if (u.keyframe) Object.assign(item, { codec, width: u.width, height: u.height });
                queue.push(item);
              },
              onAudio: (adts) => {
                if (passed) queue.push({ ts: lastTs, video: false, out: message(2, 0, 0, 0, adts, lastTs) });
              },
            }),
      );
      if (closed) return;
      sent += fresh;
      const now = Date.now();
      if (fresh > 0) lastNewAt = now;
      lastError = r.error;
      if (r.error?.code === "none") break;
      if (now - lastNewAt >= FOLLOW_QUIET_MS || now - t0 > FOLLOW_MAX_MS) break;
      await sleep(FOLLOW_EVERY_MS);
    }
    say(`followed in ${rounds} rounds over ${Date.now() - t0} ms, ${sent} video frames`);
    if (!sent) {
      send(ws, { type: "error", error: lastError?.message ?? "The HomeBase sent nothing.", code: lastError?.code });
      return ws.close();
    }
    while (queue.length && !closed) await sleep(50);
    if (closed) return;
    send(ws, { type: "ended" });
    ws.close();
  } finally {
    clearInterval(tick);
  }
}
