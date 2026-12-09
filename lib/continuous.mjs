// 24/7 (continuous) recording playback from a HomeBase 3, streamed from any moment.
//
// Wire (verified on a T8030 + S4, 2026-12-05; ids from eufy's T8030/T8172 plugins):
//  - ranges: 1700 wrapper, commandType 6000 (APP_CMD_PLAYBACK_SYNC_DATA) {begin_time, end_time, device_sn,
//    sensor_id:0} in unix seconds → a 1351 notify {cmd:6000, payload:{videos:[{start_time, stop_time}]}}.
//  - play: 1700, commandType 6001 (COMMAND_INDOOR_RECORD_PLAY) {play_type:0, cmd:0, begin_time, device_sn,
//    play_speed, …}. It starts at the first keyframe at/after begin_time. Media arrives as CMD_VIDEO_FRAME 1300 /
//    CMD_AUDIO_FRAME 1301 on channel 101, dataType 1: the usual 22-byte video header (6-byte epoch-ms stamp @14)
//    + clear Annex-B, 16-byte audio header + ADTS.
//  - play_speed 1: ~2× real time, with audio. 2–4: every frame, no audio, as fast as it can (~300×: 45 s of
//    footage in ~150 ms). 8+: keyframes only (one per ~3.4 s of footage), also ~300×.
//  - pause: the same 6001 with cmd 1 (short form {cmd:1, play_type, device_sn, play_speed, session_id, sensor_id});
//    nothing more comes ~25 ms later. resume: cmd 2 with the open fields repeated (begin_time unchanged): frames
//    follow from the exact paused position 24–42 ms later, P-frames first (keep the decoder). A far seek is cmd 1
//    then cmd 0 at the new time (first frame there 1.2–1.4 s); a later cmd 0 also replaces a paused feed. cmd 5
//    (seek with begin_time) is answered but ignored on 24/7: never sent. (research/probes-2.md §3, 2026-12-06.)
//    So the feed is throttled by pausing it far ahead of the playhead and resuming it when the queue runs low.
//
// Frames are queued here and released on the recording's own clock (× speed), into the same frames-mode
// format as low-latency live. Each released frame is stamped with the server's release time, so the browser
// paces it like a live frame whatever the speed, pause or seek.
//
// Socket messages from the page: {type:"pause"|"resume"}, {type:"seek", t: epoch ms, hold}, {type:"speed",
// value}, {type:"audio", on}. To the page: {type:"config"}, {type:"flush"} (drop what you have: a seek
// follows), {type:"error"|"ended"}.

import { AccessUnitAssembler, parseVideoFrameHeader } from "@mega-yfue/eufy-sdk";

export const PLAYBACK_CHANNEL = 101;
export const SPEEDS = [1, 2, 4, 8, 16];
const CMD_SYNC = 6000;
const CMD_PLAY = 6001;
const CMD_VIDEO = 1300;
const CMD_AUDIO = 1301;
const CHUNK_BYTES = 409_600; // the HomeBase 3 sends a unit above 400 KiB as 409,600-byte pieces (measured on channel 101)
const NO_FOOTAGE_MS = 12_000;
const IDLE_END_MS = 15_000;
const HISTORY_MS = 45_000; // released footage kept for instant backward jumps
const HISTORY_BYTES = 80 * 1024 * 1024;
const PRE_ROLL_S = 2; // a refeed starts this much early, then skips to the keyframe it continues from
// A play the HomeBase hasn't answered this long: it's stuck (older footage takes 0.3–4.6 s to start).
const REASK_MS = 8_000;
// At most one play this often, answered or not.
const MIN_FEED_GAP_MS = 1_500;
const RESUME_WAIT_MS = 3_000; // a resumed feed (cmd 2) answers in ~30 ms; nothing by then: restart it with cmd 0
const SEND_HIGH = 4 * 1024 * 1024; // unsent bytes to the page above this: hold frames back until it catches up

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
export function continuousRanges(client, rec, channel, beginSec, endSec, timeoutMs = 10_000) {
  // One at a time per station: the answer doesn't always say which query it's for, so two in flight (today's
  // refresh and yesterday's preload) could both take the first answer.
  const prev = rangeQueue.get(rec.stationSn) ?? Promise.resolve();
  const run = prev.catch(() => {}).then(() => queryRanges(client, rec, channel, beginSec, endSec, timeoutMs));
  const tail = run.catch(() => {});
  rangeQueue.set(rec.stationSn, tail);
  tail.then(() => rangeQueue.get(rec.stationSn) === tail && rangeQueue.delete(rec.stationSn));
  return run;
}
const rangeQueue = new Map();

async function queryRanges(client, rec, channel, beginSec, endSec, timeoutMs) {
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
export async function streamContinuous({ client, rec, channel, beginSec, ws, message, send, log, speed = 1, audio = false, takeEarly = () => [] }) {
  active.get(rec.stationSn)?.("Playback started somewhere else on this HomeBase");
  await client.connectStation(rec.sn);
  if (ws.readyState !== ws.OPEN) return;
  const session = sessionFor(client, rec);
  const tag = `[24/7 ${String(rec.sn).slice(0, 5)}…${String(rec.sn).slice(-2)}]`; // masked: logs stay free of full serials

  const t0 = Date.now();
  speed = SPEEDS.includes(speed) ? speed : 1;
  let wantAudio = !!audio;
  let userPaused = false;
  let paused = false; // userPaused, or holding a scrub preview
  let stepOne = false; // release the next video frame now even if paused (shows a seek target at once)
  let queue = []; // {ts, video, key, codec, width, height, out: Buffer} in recorded order
  let history = []; // released items, for instant backward seeks
  let historyBytes = 0;
  let anchor = null; // {wall, ts}: recorded ts `ts` is due at Date.now() == `wall`
  let lastReleased = null;
  let lastQueuedTs = -Infinity; // newest video stamp queued (frames at or before it are duplicates)
  let lastVideoTs = null;
  let dropAudio = false;
  let lastConfig = ""; // codec/geometry announced to the page
  let feed = 0; // the station's play_speed for the open feed (0 = none)
  let feedPaused = false; // the open feed is paused (cmd 1): far ahead of the playhead, or the user paused
  let playArgs = null; // the open feed's cmd-0 fields (a resume repeats them with cmd 2)
  let resumeWatch = null; // {at}: a resume waiting for its first frame (none within 3 s: restart the feed)
  let gate = null; // after a (re)start: {from, at, seek}: accept from the first keyframe at/after `from`
  let feedFrom = 0; // where the play last sent starts (epoch ms)
  let feedAnswered = true; // video near feedFrom has come
  let lastFeedAt = 0;
  let deferredFeed = null; // a seek waiting for the play before to be answered (the latest place wins)
  let lastFrameAt = 0;
  let awaitingSince = t0;
  const stats = { video: 0, audio: 0, dropped: 0, feeds: 0, firstMs: null };
  let assembler = new AccessUnitAssembler(() => stats.dropped++, CHUNK_BYTES);

  const feedFor = () => (speed >= 16 ? 8 : speed === 1 && wantAudio ? 1 : 2);
  const gapMs = () => (feed >= 8 || speed >= 16 ? 30_000 : 3_000); // a bigger jump is a hole in the footage
  const ahead = () => (queue.length ? queue[queue.length - 1].ts - (lastReleased ?? queue[0].ts) : 0);
  const lowMs = () => Math.max(15_000, 4_000 * speed);
  const highMs = () => lowMs() + 30_000 * Math.max(1, speed / 2);

  /** Pause the station's feed (cmd 1, short form): it stays open, and cmd 2 carries on from this exact place. */
  const pauseFeed = () => {
    feedPaused = true;
    resumeWatch = null;
    control(session, channel, CMD_PLAY, { cmd: 1, play_type: 0, device_sn: rec.sn, play_speed: 1, session_id: 125, sensor_id: 0 });
  };

  /** Resume the paused feed (cmd 2, the open fields repeated): P-frames follow at once, the decoder carries on. */
  const resumeFeed = () => {
    feedPaused = false;
    resumeWatch = { at: Date.now() };
    lastFrameAt = Date.now(); // (the idle-end clock: the pause wasn't idleness; else a short queue could "end" before the watchdog)
    control(session, channel, CMD_PLAY, { ...playArgs, cmd: 2 });
  };

  /** End the open feed (a playing one is paused with cmd 1 first; a paused one needs nothing more). */
  const halt = () => {
    if (!feed) return;
    const wasPaused = feedPaused;
    feed = 0;
    feedPaused = false;
    resumeWatch = null;
    if (wasPaused) return;
    try {
      control(session, channel, CMD_PLAY, { cmd: 1, play_type: 0, device_sn: rec.sn, play_speed: 1, session_id: 125, sensor_id: 0 });
    } catch {}
  };

  /**
   * (Re)start the station's feed with cmd 0 (a far seek, a speed/audio change, a failed resume). A seek starts at
   * `fromTs` and takes the first keyframe the station sends; a continuation starts a little early and skips to
   * the keyframe at `fromTs`.
   */
  const startFeed = (fromTs, { seek = false } = {}) => {
    // A search still under way is simply replaced: the pause and the new play cancel it. (Measured 2026-12-08:
    // sent 0.3–3 s into a slow search on the same connection, the new place played 0.5–1.9 s later, 8 of 8; a play
    // on a fresh connection right after giving a search up never answered, 0 of 3.) Never more than one play every
    // MIN_FEED_GAP_MS, though, the latest place winning: three in as many seconds wedged it.
    const now = Date.now();
    if (seek && feed && now - lastFeedAt < MIN_FEED_GAP_MS) {
      deferredFeed = fromTs;
      gate = { from: fromTs, at: now, seek };
      awaitingSince = now;
      return;
    }
    deferredFeed = null;
    feedFrom = fromTs;
    feedAnswered = false;
    lastFeedAt = now;
    halt();
    feed = feedFor();
    stats.feeds++;
    gate = { from: fromTs, at: Date.now(), seek };
    awaitingSince = lastFrameAt = Date.now();
    assembler.discard();
    assembler = new AccessUnitAssembler(() => stats.dropped++, CHUNK_BYTES);
    playArgs = {
      play_type: 0,
      cmd: 0,
      begin_time: Math.floor(fromTs / 1000) - (seek ? 0 : PRE_ROLL_S),
      device_sn: rec.sn,
      file_path: "",
      play_speed: feed,
      session_id: 125,
      index: 0,
      sensor_id: 0,
      key: null,
    };
    control(session, channel, CMD_PLAY, playArgs);
  };

  /**
   * The feed has to change (speed tier, audio): drop what's queued after the next keyframe a moment ahead of
   * the playhead and continue from there with the new feed, so the change shows almost at once.
   */
  const refeed = () => {
    if (gate || feedFor() === feed) return; // a starting feed re-checks once its first frame lands
    const lead = lastReleased === null ? 0 : lastReleased + (feedFor() === 1 ? 1500 : 300);
    const k = queue.findIndex((q) => q.key && q.ts >= lead);
    let resume;
    if (k >= 0) {
      resume = queue[k].ts;
      queue.length = k;
      lastQueuedTs = queue.findLast((q) => q.video)?.ts ?? lastReleased ?? -Infinity;
    } else if (lastQueuedTs > -Infinity) resume = lastQueuedTs + 1;
    else return;
    startFeed(resume);
  };

  // The station runs far ahead of playback (or the user paused with a few seconds in hand): pause its feed, and
  // resume it when the queue runs low. Nothing is cut: frames still in flight after the pause belong to it.
  const throttle = () => {
    if (!feed || gate) return;
    if (!feedPaused) {
      if (ahead() > highMs() || (userPaused && ahead() >= 3_000)) pauseFeed();
    } else if (!userPaused && ahead() < lowMs()) resumeFeed();
  };

  const onData = (f) => {
    if (f.channel !== PLAYBACK_CHANNEL || !feed) return;
    // An answer to the play last sent: video near where it starts (not what's still in flight from the one before).
    if (!feedAnswered && f.commandId === CMD_VIDEO && f.raw.length >= 22) {
      const vts = f.raw.readUIntLE(14, 6);
      if (vts >= feedFrom - 10_000 && vts <= feedFrom + 120_000) feedAnswered = true;
    }
    if (deferredFeed !== null) return; // footage from the place before: a new feed is about to replace it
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
        if (gate) {
          // Frames of the feed this one replaced can still be in flight: before the first real frame, skip
          // anything before the start point, or (after a seek) well after it and arriving at once.
          if (!u.keyframe || ts < gate.from) continue;
          if (gate.seek && ts > gate.from + 15_000 && Date.now() - gate.at < 600) continue;
          gate = null;
          stats.firstMs ??= Date.now() - t0;
          if (feedFor() !== feed) setImmediate(() => guard(refeed)); // speed/audio changed while this feed was starting
        }
        if (ts <= lastQueuedTs) {
          dropAudio = true; // a duplicate (an old feed's frame we already have)
          continue;
        }
        dropAudio = false;
        lastFrameAt = Date.now();
        if (resumeWatch) {
          log.info?.(`${tag} resumed: first frame ${lastFrameAt - resumeWatch.at} ms after cmd 2`);
          resumeWatch = null;
        }
        lastQueuedTs = lastVideoTs = ts;
        stats.video++;
        const item = { ts, video: true, key: u.keyframe, out: message(1, u.keyframe ? 1 : 0, 0, 0, u.data, ts) };
        if (u.keyframe) Object.assign(item, { codec: sniffCodec(u.data), width: u.width, height: u.height });
        queue.push(item);
      }
    } else if (f.commandId === CMD_AUDIO) {
      const raw = f.raw;
      if (gate || dropAudio || lastVideoTs === null || raw.length <= 16 || raw[5] !== 0) return; // AAC-LC only
      stats.audio++;
      queue.push({ ts: lastVideoTs, video: false, out: message(2, 0, 0, 0, raw.subarray(16), lastVideoTs) });
    }
    throttle();
  };

  const emit = (it) => {
    if (ws.readyState !== ws.OPEN) return;
    if (it.video) {
      if (it.key) {
        const cfg = `${it.codec}/${it.width}x${it.height}`;
        if (cfg !== lastConfig) {
          lastConfig = cfg;
          send(ws, { type: "config", codec: it.codec, width: it.width, height: it.height });
        }
      } else if (!lastConfig) return; // nothing decodable before the first keyframe
      it.out.writeUInt32BE(Date.now() >>> 0, 4); // the page paces frames by release time
    } else if (speed !== 1) return; // no audio off 1×
    ws.send(it.out);
  };

  const remember = (it) => {
    history.push(it);
    historyBytes += it.out.length;
    while (history.length && (history[0].ts < it.ts - HISTORY_MS || historyBytes > HISTORY_BYTES)) historyBytes -= history.shift().out.length;
  };

  /**
   * Run a timer / socket callback: a throw here (the P2P session closed under us, so `control` can't send)
   * would otherwise escape into a Node timer and take the whole server down.
   */
  const guard = (fn) => {
    if (stopped) return;
    try {
      fn();
    } catch (e) {
      log.warn?.(`${tag} ${e.message}`);
      stop(e.message);
    }
  };
  const onClose = () => stop("The connection to the HomeBase dropped");
  const onDataGuarded = (f) => guard(() => onData(f));

  // Release queued frames on the recording's clock.
  const tick = setInterval(() => guard(() => {
    const now = Date.now();
    while (queue.length && (!paused || stepOne)) {
      // The page can't take them as fast as they're due: keep them here (the queue grows, so the feed pauses behind
      // them), and the starved-clock reset below resumes without a burst.
      if (ws.bufferedAmount > SEND_HIGH) break;
      const it = queue[0];
      if (!anchor || it.ts - lastReleased > gapMs() || it.ts < lastReleased - 1000) anchor = { wall: now, ts: it.ts };
      const due = anchor.wall + (it.ts - anchor.ts) / speed;
      if (due > now && !stepOne) break;
      if (now - due > 1000) anchor = { wall: now, ts: it.ts }; // starved: don't burst to catch up
      queue.shift();
      remember(it);
      lastReleased = it.ts;
      emit(it);
      if (stepOne && it.video) {
        stepOne = false;
        anchor = null;
      }
    }
    throttle();
    if (resumeWatch && now - resumeWatch.at > RESUME_WAIT_MS) {
      // The paused feed didn't carry on (dropped by the HomeBase meanwhile?): open it again where it stopped.
      log.info?.(`${tag} no frame ${now - resumeWatch.at} ms after resuming: restarting the feed`);
      resumeWatch = null;
      const from = lastQueuedTs > -Infinity ? lastQueuedTs + 1 : lastReleased !== null ? lastReleased + 1 : null;
      if (from !== null) startFeed(from);
    }
    if (deferredFeed !== null && now - lastFeedAt >= MIN_FEED_GAP_MS) startFeed(deferredFeed, { seek: true });
    // (Only while the play is still awaited: once its first frame is through, footage that began past a hole is no reason to stop.)
    if (feed && gate && !feedAnswered && now - lastFeedAt > REASK_MS) {
      log.info?.(`${tag} nothing from the HomeBase ${now - lastFeedAt} ms after asking: stuck`);
      send(ws, { type: "error", error: "the HomeBase stopped answering" });
      ws.close();
    } else if (feed && gate && now - awaitingSince > NO_FOOTAGE_MS) {
      send(ws, { type: "error", error: "the HomeBase sent no footage for that time" });
      ws.close();
    } else if (feed && !gate && !paused && !queue.length && now - lastFrameAt > IDLE_END_MS) {
      send(ws, { type: "ended" });
      ws.close();
    }
  }), 8);

  /** Jump to recorded time `t` (epoch ms): from what's buffered when it's there, else restart the feed. */
  const seek = (t, hold) => {
    send(ws, { type: "flush" });
    lastConfig = "";
    paused = hold || userPaused;
    stepOne = true;
    anchor = null;
    const all = history.concat(queue);
    let k = -1;
    for (let i = all.length - 1; i >= 0; i--) {
      if (all[i].key && all[i].ts <= t) {
        k = i;
        break;
      }
    }
    if (k >= 0 && all[k].ts >= t - 6_000 && lastQueuedTs >= t && !gate) {
      history = all.slice(0, k);
      historyBytes = history.reduce((n, it) => n + it.out.length, 0);
      queue = all.slice(k);
      lastReleased = null;
      throttle();
      return;
    }
    // The play under way (or waiting its turn) is already for this place, e.g. the open a hold-seek follows at once:
    // its answer is this seek's. Asking again would wait out MIN_FEED_GAP_MS, drop that answer meanwhile and play
    // twice (~1.8 s later). (Its first keyframe is at or after `from`, and a seek's own play starts PRE_ROLL_S before
    // `t`: anything from there to `t` is the same place. Nothing is queued while a gate waits.)
    if (gate?.seek && t >= gate.from && t - gate.from <= PRE_ROLL_S * 1000) return;
    queue = [];
    history = [];
    historyBytes = 0;
    lastReleased = null;
    lastQueuedTs = -Infinity;
    lastVideoTs = null;
    startFeed((Math.floor(t / 1000) - PRE_ROLL_S) * 1000, { seek: true });
  };

  let stopped = false;
  /** Stop; with a reason, tell the page why first (it shows the error and offers a retry). */
  const stop = (reason) => {
    if (stopped) return;
    stopped = true;
    clearInterval(tick);
    session.off("data", onDataGuarded);
    session.off("close", onClose);
    if (typeof reason === "string" && ws.readyState === ws.OPEN) send(ws, { type: "error", error: reason });
    if (active.get(rec.stationSn) === stop) active.delete(rec.stationSn);
    halt();
    log.info?.(`${tag} stopped after ${Math.round((Date.now() - t0) / 1000)} s: first frame ${stats.firstMs} ms, ${stats.video} video, ${stats.audio} audio, ${stats.dropped} dropped, ${stats.feeds} feeds`);
    if (ws.readyState === ws.OPEN) ws.close();
  };
  // (Again: another start on this HomeBase may have got in while this one was connecting.)
  active.get(rec.stationSn)?.("Playback started somewhere else on this HomeBase");
  active.set(rec.stationSn, stop);
  ws.on("close", () => stop());

  const onMessage = (m) => {
    if (stopped) return; // a message still in flight from a playback another one replaced: it must not steer the HomeBase
    let j;
    try {
      j = JSON.parse(String(m));
    } catch {
      return;
    }
    try {
      if (j?.type === "pause") paused = userPaused = true;
      else if (j?.type === "resume") {
        userPaused = paused = false;
        anchor = null;
      } else if (j?.type === "seek" && Number.isFinite(j.t) && j.t < Date.now()) seek(Math.floor(j.t), !!j.hold);
      else if (j?.type === "speed" && SPEEDS.includes(j.value) && j.value !== speed) {
        speed = j.value;
        anchor = null;
        refeed();
      } else if (j?.type === "audio") {
        wantAudio = !!j.on;
        refeed();
      }
    } catch (e) {
      send(ws, { type: "error", error: e.message });
    }
  };

  session.on("data", onDataGuarded);
  session.on("close", onClose);
  guard(() => startFeed(beginSec * 1000, { seek: true })); // (a throw here stops the tick too)
  ws.on("message", onMessage);
  for (const m of takeEarly()) onMessage(m); // sent while we were connecting (a hold-seek on open)
}
