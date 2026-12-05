// 24/7 (continuous) recording playback from a HomeBase 3, streamed from any moment.
//
// Wire (verified on a T8030 + S4, 2026-12-05; ids from eufy's T8030/T8172 plugins):
//  - ranges: 1700 wrapper, commandType 6000 (APP_CMD_PLAYBACK_SYNC_DATA) {begin_time, end_time, device_sn,
//    sensor_id:0} in unix seconds → a 1351 notify {cmd:6000, payload:{videos:[{start_time, stop_time}]}}.
//  - play: 1700, commandType 6001 (COMMAND_INDOOR_RECORD_PLAY) {play_type:0, cmd:0, begin_time, device_sn, …}.
//    The station answers code 0, then CMD_VIDEO_FRAME 1300 / CMD_AUDIO_FRAME 1301 arrive on channel 101,
//    dataType 1: the usual 22-byte video header + clear Annex-B, 16-byte audio header + ADTS.
//  - stop: the same 6001 with cmd 1. cmd 3 pauses the feed, but nothing tried resumes it (0, 2, 3, 4, 5, 6).
//
// The station sends faster than real time, so frames are queued here and released on their own clock.

import { AccessUnitAssembler, parseVideoFrameHeader } from "@mega-yfue/eufy-sdk";

export const PLAYBACK_CHANNEL = 101;
const CMD_SYNC = 6000;
const CMD_PLAY = 6001;
const CMD_VIDEO = 1300;
const CMD_AUDIO = 1301;
const CHUNK_BYTES = 400_000; // HomeBase 3 splits units above this (same as its recording downloads)
const FIRST_FRAME_MS = 12_000;
const IDLE_END_MS = 15_000;
const GAP_MS = 3_000;
const AHEAD_HIGH_MS = 45_000; // stop the feed when this much footage is queued…
const AHEAD_LOW_MS = 15_000; // …and restart it when the queue is down to this // a jump in recorded time bigger than this is a hole in the footage: skip it

/** stationSn → stop() of the playback currently running there (the station serves one at a time). */
const active = new Map();

function sessionFor(client, rec) {
  const session = client.getP2pSessions().get(rec.stationSn);
  if (!session) throw new Error("no P2P session to the HomeBase");
  return session;
}

/** Send one 1700-wrapped control command to the station. */
function control(session, channel, commandType, data) {
  if (!session.sendRawLevel2(JSON.stringify({ commandType, data }), channel, 1700)) throw new Error("HomeBase not connected");
}

/**
 * The time ranges holding continuous footage between two unix-second times.
 * @returns {Promise<{start:number, end:number}[]>} unix seconds
 */
export async function continuousRanges(client, rec, channel, beginSec, endSec, timeoutMs = 10_000) {
  await client.connectStation(rec.sn);
  const session = sessionFor(client, rec);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => done(new Error("the HomeBase didn't answer the 24/7 range query")), timeoutMs);
    const onData = (f) => {
      const j = f.json;
      if (j?.cmd !== CMD_SYNC || typeof j.payload !== "object" || !j.payload) return;
      if (j.payload.begin_time !== undefined && Number(j.payload.begin_time) !== beginSec) return;
      const videos = Array.isArray(j.payload.videos) ? j.payload.videos : [];
      done(null, videos.map((v) => ({ start: Number(v.start_time), end: Number(v.stop_time) })).filter((v) => v.end > v.start));
    };
    const done = (err, value) => {
      clearTimeout(timer);
      session.off("data", onData);
      err ? reject(err) : resolve(value);
    };
    session.on("data", onData);
    try {
      control(session, channel, CMD_SYNC, { begin_time: beginSec, end_time: endSec, device_sn: rec.sn, sensor_id: 0 });
    } catch (e) {
      done(e);
    }
  });
}

/** First NAL types → "h264" | "h265" (a HEVC keyframe carries its VPS, header byte 0x40). */
function sniffCodec(au) {
  for (let i = 0; i + 4 < au.length && i < 4096; i++) {
    if (au[i] === 0 && au[i + 1] === 0 && au[i + 2] === 1 && au[i + 3] === 0x40) return "h265";
  }
  return "h264";
}

/**
 * Stream continuous footage from `beginSec` to a WebSocket, in the frames-mode message format.
 * `message(kind, flags, audioCodec, sourceTs, data, wallMs)` builds a binary frame; `send(ws, obj)` a JSON one.
 */
export async function streamContinuous({ client, rec, channel, beginSec, ws, message, send, log }) {
  active.get(rec.stationSn)?.();
  await client.connectStation(rec.sn);
  if (ws.readyState !== ws.OPEN) return;
  const session = sessionFor(client, rec);

  const t0 = Date.now();
  const queue = []; // {ts, key?, out: Buffer | object} in arrival order
  let anchor = null; // {wall, ts}: recorded ts `ts` is due at Date.now() == `wall`
  let lastReleased = null;
  let lastVideoTs = null;
  let firstTs = null;
  let lastFrameAt = 0;
  let codec, width, height;
  let paused = false; // viewer pause: hold releases (the feed is throttled below like any other backlog)
  let held = null; // feed stopped for being too far ahead: {resumeTs} = keyframe to resume at
  let skipUntil = null; // after a restart: drop frames until the keyframe at this stamp
  const stats = { video: 0, audio: 0, dropped: 0, restarts: 0 };
  const assembler = new AccessUnitAssembler(() => stats.dropped++, CHUNK_BYTES);

  // The header's 6-byte stamp @14 is epoch ms on the HomeBase 3; fall back to begin + offset if it isn't.
  const wallOf = (ts) => (ts > 1e12 ? ts : beginSec * 1000 + (ts - (firstTs ?? ts)));
  const ahead = () => (queue.length ? queue[queue.length - 1].ts - (lastReleased ?? queue[0].ts) : 0);

  const play = (begin) =>
    control(session, channel, CMD_PLAY, { play_type: 0, cmd: 0, begin_time: begin, device_sn: rec.sn, file_path: "", play_speed: 1, session_id: 125, index: 0, sensor_id: 0, key: null });
  const halt = () => control(session, channel, CMD_PLAY, { cmd: 1, play_type: 0, device_sn: rec.sn, play_speed: 1, session_id: 125, sensor_id: 0 });

  // The station has no working resume (pause = cmd 3 sticks), so throttle it with stop/start: cut the
  // queue back to its last keyframe, stop; later restart a little before that keyframe and skip to it.
  // Recordings have fixed keyframes, so the join is seamless.
  const throttle = () => {
    if (!held && ahead() > AHEAD_HIGH_MS) {
      let k = queue.length - 1;
      while (k > 0 && !queue[k].key) k--;
      if (k <= 0) return;
      held = { resumeTs: queue[k].ts };
      queue.length = k;
      lastVideoTs = queue.findLast((q) => q.key !== undefined)?.ts ?? lastVideoTs;
      assembler.discard?.();
      halt();
      log.info?.(`[24/7 ${rec.sn}] ${Math.round(ahead() / 1000)} s queued: feed stopped`);
    } else if (held && ahead() < AHEAD_LOW_MS) {
      skipUntil = held.resumeTs;
      held = null;
      stats.restarts++;
      lastFrameAt = Date.now();
      play(Math.floor(skipUntil / 1000) - 2);
      log.info?.(`[24/7 ${rec.sn}] ${Math.round(ahead() / 1000)} s queued: feed restarted`);
    }
  };

  const onData = (f) => {
    if (f.channel !== PLAYBACK_CHANNEL) return;
    if (held) return; // stragglers from the stopped feed
    if (f.commandId === CMD_VIDEO) {
      const raw = f.raw;
      if (raw.length < 22) return;
      const ts = raw.readUIntLE(14, 6);
      const units = assembler.push(raw, (p) => {
        const h = parseVideoFrameHeader(p);
        const end = 22 + (h?.payloadLength ?? 0);
        return h && p.length >= end ? p.subarray(22, end) : undefined;
      });
      for (const u of units) {
        lastFrameAt = Date.now();
        if (skipUntil !== null) {
          if (!u.keyframe || ts < skipUntil) continue;
          skipUntil = null;
        }
        if (firstTs === null) {
          // Frames of the stream this one replaced can still be in flight: before the first real frame,
          // skip anything stamped well before the requested time, or well after it and arriving at once.
          const want = beginSec * 1000;
          if (ts < want - 5000 || (ts > want + 10_000 && Date.now() - t0 < 400)) continue;
          if (!u.keyframe) continue;
          firstTs = ts;
          log.info?.(`[24/7 ${rec.sn}] first frame after ${Date.now() - t0} ms, ${u.width}x${u.height}`);
        }
        if (u.keyframe) {
          const c = sniffCodec(u.data);
          if (c !== codec || u.width !== width || u.height !== height) {
            codec = c;
            width = u.width;
            height = u.height;
            queue.push({ ts, out: { type: "config", codec, width, height } });
          }
        }
        if (!codec) continue; // wait for the first keyframe
        lastVideoTs = ts;
        stats.video++;
        queue.push({ ts, key: u.keyframe, out: message(1, u.keyframe ? 1 : 0, 0, ts % 2 ** 32, u.data, wallOf(ts)) });
      }
    } else if (f.commandId === CMD_AUDIO) {
      const raw = f.raw;
      if (skipUntil !== null || lastVideoTs === null || raw.length <= 16 || raw[5] !== 0) return; // AAC-LC only
      stats.audio++;
      queue.push({ ts: lastVideoTs, out: message(2, 0, 0, 0, raw.subarray(16), wallOf(lastVideoTs)) });
    }
    throttle();
  };

  // Release queued frames on the recording's own clock.
  const tick = setInterval(() => {
    const now = Date.now();
    while (queue.length && !paused) {
      const it = queue[0];
      if (!anchor || it.ts - lastReleased > GAP_MS || it.ts < lastReleased - 1000) anchor = { wall: now, ts: it.ts };
      const due = anchor.wall + (it.ts - anchor.ts);
      if (due > now) break;
      if (now - due > 1000) anchor = { wall: now, ts: it.ts }; // starved: don't burst to catch up
      queue.shift();
      lastReleased = it.ts;
      if (ws.readyState !== ws.OPEN) continue;
      if (Buffer.isBuffer(it.out)) ws.send(it.out);
      else send(ws, it.out);
    }
    if (held) throttle();
    if (firstTs === null && now - t0 > FIRST_FRAME_MS) {
      send(ws, { type: "error", error: "the HomeBase sent no footage for that time" });
      ws.close();
    } else if (firstTs !== null && !held && !paused && !queue.length && now - lastFrameAt > IDLE_END_MS) {
      send(ws, { type: "ended" });
      ws.close();
    }
  }, 10);

  let stopped = false;
  const stop = () => {
    if (stopped) return;
    stopped = true;
    clearInterval(tick);
    session.off("data", onData);
    if (active.get(rec.stationSn) === stop) active.delete(rec.stationSn);
    try {
      if (!held) halt();
    } catch {}
    log.info?.(`[24/7 ${rec.sn}] stopped after ${Math.round((Date.now() - t0) / 1000)} s: ${stats.video} video, ${stats.audio} audio, ${stats.dropped} dropped, ${stats.restarts} refills`);
    if (ws.readyState === ws.OPEN) ws.close();
  };
  active.set(rec.stationSn, stop);
  ws.on("close", stop);
  // Viewer controls: {type:"pause"} / {type:"resume"}.
  ws.on("message", (m) => {
    let j;
    try {
      j = JSON.parse(String(m));
    } catch {
      return;
    }
    if (j?.type === "pause") paused = true;
    else if (j?.type === "resume" && paused) {
      paused = false;
      anchor = null;
    }
  });

  session.on("data", onData);
  play(beginSec);
  send(ws, { type: "started", begin: beginSec });
}
