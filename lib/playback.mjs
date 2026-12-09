// Playback of event recordings stored on a HomeBase 3.
//
// Listing: the station's own event album query, the one the eufy app's event list uses: a CMD_DATABASE
// read of `history_record_info` with inner cmd 10011 (APP_CMD_QUERY_EVENT_ALBUM_LIST, the SDK's
// DB_QUERY.COMBINATION_WITH_AI) and `start_date = end_date = yyyyMMdd`. It answers that day's rows for
// every camera on the station, newest first, grouped with companion tables (person crops, heat map, …).
// The SDK's own `queryRecordPage` (inner cmd 10017) is refused by this station (-6006), and a full-table
// read only holds rows since the station's last restart.
//
// Download: the SDK's HomeBase 3 download builds `/zx/emmcdata/…` paths, but a station with an
// expansion drive stores recordings under `/zx/hdd_data1/…`. The row's own `storage_path` is used instead,
// through the SDK's internal `startRecordingDownload` (P2P command router) with a station description
// whose `path` answers that path, so the SDK's transfer and decoding are reused unchanged.
//
// The elementary streams are wrapped in MP4 with ffmpeg (stream copy, no re-encode) and cached on disk.

import { spawn } from "node:child_process";
import { mkdirSync, existsSync, statSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

const ALBUM_QUERY = 10011;
const EVENT_COUNT_QUERY = 10013; // GET_EVENT_COUNT: each camera's event count + latest event picture
const THUMB_RE = /^\/zx\/[a-z0-9_]+\/Camera\d+\/\d{6}\/\d{14}\/[A-Za-z0-9_]+\.jpg$/;
const DAY_COUNT = 250; // rows per day read; a busy day here is ~90 across all cameras
export const PATH_RE = /^\/zx\/[a-z0-9_]+\/Camera\d+\/\d{6}\/\d{14}\/\d{14}\.zxvideo$/;
const HB3_STATION = { sealed: false, finishChannel: 255, chunkBytes: 400_000, missingCode: -111 };
const CACHE_MAX_BYTES = 1.5 * 1024 ** 3;
const CACHE_MAX_AGE_MS = 7 * 24 * 3600_000;

// detection_type bits in record_crop_picture_info (HomeBase 3, checked against the crop file names:
// det_face, det_body, det_car, det_pet).
const DETECTION_BITS = [
  [1 | 2, "person"],
  [4, "vehicle"],
  [8, "pet"],
];

/** detection bits → ["person", "vehicle", …]; nothing recognised → ["motion"]. */
function detectionTypes(bits) {
  const out = DETECTION_BITS.filter(([mask]) => bits & mask).map(([, name]) => name);
  return out.length ? out : ["motion"];
}

export class Playback {
  /**
   * @param {() => import("@mega-yfue/eufy-sdk").EufyMega} getClient
   * @param {string} cacheDir where downloaded clips are kept as MP4
   */
  constructor(getClient, cacheDir, logger = console, { stationOf } = {}) {
    this.getClient = getClient;
    this.stationOf = stationOf; // sn → stationSn from the server's cached device list (else a cloud list per call)
    this.pending = new Map(); // in-flight station reads, shared by concurrent callers
    this.cacheDir = cacheDir;
    this.logger = logger;
    this.dayCache = new Map(); // `${stationSn}|${day}` → {at, rows, crops}
    this.stationQueues = new Map(); // one DB read / download at a time per station
    this.clipJobs = new Map(); // `${sn}|${id}` → Promise<file>
    mkdirSync(cacheDir, { recursive: true });
    this.prune();
  }

  /** Run `fn` after everything queued on this station; the station serves one DB read or download at a time. */
  queue(stationSn, fn) {
    const prev = this.stationQueues.get(stationSn) ?? Promise.resolve();
    const next = prev.catch(() => {}).then(fn);
    this.stationQueues.set(stationSn, next);
    return next;
  }

  async station(sn) {
    const stationSn = this.stationOf ? await this.stationOf(sn) : (await this.getClient().getDevices()).find((d) => d.sn === sn)?.stationSn;
    if (!stationSn) throw Object.assign(new Error("no station for this camera"), { status: 404 });
    return stationSn;
  }

  /** `load()` once per key at a time: a second caller while it runs gets the same promise. */
  shared(key, load) {
    let job = this.pending.get(key);
    if (!job) {
      job = load().finally(() => this.pending.delete(key));
      this.pending.set(key, job);
    }
    return job;
  }

  /** Each camera's event summary (GET_EVENT_COUNT): newest event picture per camera, cached 20 s. */
  async summary(stationSn) {
    const hit = this.thumbPaths?.get(stationSn);
    if (hit && Date.now() - hit.at <= 20_000) return hit;
    return this.shared(`sum|${stationSn}`, async () => {
      const rows = await this.queue(stationSn, () =>
        this.getClient().readStationTable(stationSn, "history_record_info", { innerCmd: EVENT_COUNT_QUERY, query: {}, timeoutMs: 15_000 }),
      );
      const entry = { at: Date.now(), rows: new Map(rows.map((r) => [r.device_sn, r.payload ?? {}])) };
      (this.thumbPaths ??= new Map()).set(stationSn, entry);
      return entry;
    });
  }

  /** One day's rows for the whole station, cached (today's for 30 s, older days for 10 min). */
  async stationDay(stationSn, day) {
    const key = `${stationSn}|${day}`;
    const hit = this.dayCache.get(key);
    const today = day === ymd(new Date());
    if (hit && Date.now() - hit.at < (today ? 30_000 : 600_000)) return hit;
    return this.shared(`day|${key}`, () => this.readDay(stationSn, day, key));
  }

  async readDay(stationSn, day, key) {
    const groups = await this.queue(stationSn, () =>
      this.getClient().readStationTable(stationSn, "history_record_info", {
        innerCmd: ALBUM_QUERY,
        query: {
          count: DAY_COUNT,
          start_date: day,
          end_date: day,
          start_id: 0,
          end_id: 1,
          flag: 0,
          need_ai: 1,
          res_unzip: 1,
          update_time: "0",
          start_time: "0",
          alarm_id: "",
        },
        timeoutMs: 30_000,
      }),
    );
    const table = (name) => groups.find((g) => g?.table_name === name)?.payload ?? [];
    const entry = { at: Date.now(), rows: table("history_record_info"), crops: table("record_crop_picture_info"), people: table("person_basic_info") };
    if (entry.rows.length >= DAY_COUNT) this.logger.warn(`[playback] ${day}: ${DAY_COUNT}+ rows, the oldest may be cut off`);
    this.dayCache.set(key, entry);
    return entry;
  }

  /**
   * The newest day before `before` (yyyyMMdd) with a finished recording from one of `sns` (any of the station's
   * cameras when null) and, if `type` is given, of that kind: one station read per 30-day window (the HomeBase takes a
   * date range), back up to `maxDays`. So the Events page can skip straight over a long quiet stretch, as the eufy app
   * does, instead of reading it a day at a time. Returns "yyyy-MM-dd" or null.
   */
  async lastEventDay(stationSn, sns, before, type = null, maxDays = 45) {
    const beforeIso = `${before.slice(0, 4)}-${before.slice(4, 6)}-${before.slice(6, 8)}`;
    // 1. Each camera's newest event, from the station's per-camera summary (its folder carries the date): a camera
    //    quiet since then is answered in one read, however long ago that was.
    if (!type) {
      const latest = await this.latestEventDays(stationSn);
      const days = (sns ?? [...latest.keys()]).map((sn) => latest.get(sn)).filter(Boolean);
      const older = days.filter((d) => d < beforeIso).sort().at(-1);
      if (older && !days.some((d) => d >= beforeIso)) return older;
    }
    // 2. Otherwise step back a day at a time (the HomeBase answers one day per read; day reads are cached).
    const d0 = new Date(Number(before.slice(0, 4)), Number(before.slice(4, 6)) - 1, Number(before.slice(6, 8)));
    for (let n = 1; n <= maxDays; n++) {
      const d = new Date(d0.getFullYear(), d0.getMonth(), d0.getDate() - n);
      const { rows, crops } = await this.stationDay(stationSn, ymd(d));
      const detected = new Map();
      if (type) for (const c of crops) detected.set(String(c.record_id), (detected.get(String(c.record_id)) ?? 0) | Number(c.detection_type || 0));
      const hit = rows.some((r) => (!sns || sns.includes(r.device_sn)) && PATH_RE.test(r.storage_path ?? "") && r.end_time && !r.end_time.startsWith("0000") &&
        (!type || detectionTypes(detected.get(String(r.record_id)) ?? 0).includes(type)));
      if (hit) return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
    }
    return null;
  }

  /** sn → "yyyy-MM-dd" of each camera's newest event (the station's GET_EVENT_COUNT summary, cached 20 s). */
  async latestEventDays(stationSn) {
    const hit = await this.summary(stationSn);
    const out = new Map();
    for (const [sn, p] of hit.rows) {
      const m = String(p?.crop_hb3_path ?? "").match(/\/(\d{4})(\d{2})(\d{2})\d{6}\/[^/]+$/);
      if (m) out.set(sn, `${m[1]}-${m[2]}-${m[3]}`);
    }
    return out;
  }



  /** A camera's finished recordings for `day` (yyyyMMdd), oldest first. Times are the station's local time. */
  async events(sn, day) {
    if (!/^\d{8}$/.test(day)) throw Object.assign(new Error("day must be yyyyMMdd"), { status: 400 });
    const stationSn = await this.station(sn);
    const { rows, crops, people } = await this.stationDay(stationSn, day);
    // What each recording caught: the station's AI crops carry a detection_type bit per crop, and the face each
    // person crop matched (person_id → the station's face list; "StrangerN" entries are the unfamiliar ones).
    const names = new Map();
    for (const p of people ?? []) {
      const n = String(p.name ?? "").trim();
      if (n && !/^stranger\d*$/i.test(n)) names.set(String(p.person_id), n);
    }
    const detected = new Map(); // record_id → bits
    const seen = new Map(); // record_id → Set of names
    for (const c of crops) {
      const id = String(c.record_id);
      detected.set(id, (detected.get(id) ?? 0) | Number(c.detection_type || 0));
      const n = names.get(String(c.person_id));
      if (n) (seen.get(id) ?? seen.set(id, new Set()).get(id)).add(n);
    }

    return rows
      .filter((r) => r.device_sn === sn && PATH_RE.test(r.storage_path ?? "") && r.end_time && !r.end_time.startsWith("0000"))
      .map((r) => ({
        id: String(r.record_id),
        start: r.start_time, // "yyyy-MM-dd HH:mm:ss", station local
        end: r.end_time,
        startSec: secOfDay(r.start_time),
        endSec: secOfDay(r.end_time),
        tz: r.time_zone,
        frames: r.frame_num,
        trigger: r.trigger_type,
        types: detectionTypes(detected.get(String(r.record_id)) ?? 0),
        people: [...(seen.get(String(r.record_id)) ?? [])],

        cached: existsSync(this.clipFile(sn, String(r.record_id))),
      }))
      .sort((a, b) => a.start.localeCompare(b.start));
  }

  /**
   * The picture of each camera's latest event, the one the eufy app shows on its device list. The station
   * answers a `history_record_info` read with inner cmd 10013 (GET_EVENT_COUNT) with one row per camera:
   * `{device_sn, payload:{crop_hb3_path, event_count}}`, the path being the event folder's `snapshort.jpg`.
   * The JPEG itself comes over P2P with CMD_DATABASE_IMAGE (plain JPEG). Paths are cached 20 s, images
   * by path (a new event means a new path).
   */
  async latestThumb(sn) {
    const stationSn = await this.station(sn);
    const hit = await this.summary(stationSn);
    const file = hit.rows.get(sn)?.crop_hb3_path;
    if (!file || !THUMB_RE.test(file)) throw Object.assign(new Error("no event picture yet"), { status: 404 });
    this.thumbImages ??= new Map(); // path → Promise<Buffer>
    let job = this.thumbImages.get(file);
    if (!job) {
      job = this.queue(stationSn, () => this.stationImage(stationSn, file));
      job.catch(() => this.thumbImages.delete(file));
      this.thumbImages.set(file, job);
      while (this.thumbImages.size > 300) this.thumbImages.delete(this.thumbImages.keys().next().value);
    }
    // "…/Camera06/202612/20261205055348/snapshort.jpg" → the event's local time
    const m = file.match(/\/(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})\/[^/]+$/);
    return { jpeg: await job, path: file, at: m ? `${m[1]}-${m[2]}-${m[3]} ${m[4]}:${m[5]}:${m[6]}` : null };
  }

  /**
   * One event's picture: the `snapshort.jpg` in its recording's folder on the station's disk (as the app reads
   * them), over P2P. Cached in memory by path (an event's picture never changes).
   */
  async eventThumb(sn, id) {
    if (!/^\d{8,}$/.test(id)) throw Object.assign(new Error("bad event id"), { status: 400 });
    const stationSn = await this.station(sn);
    const day = id.slice(0, 8);
    const row = (await this.stationDay(stationSn, day)).rows.find((r) => String(r.record_id) === id);
    if (!row || row.device_sn !== sn || !PATH_RE.test(row.storage_path ?? "")) throw Object.assign(new Error("recording not found"), { status: 404 });
    const file = row.storage_path.replace(/\/[^/]+$/, "/snapshort.jpg");
    if (!THUMB_RE.test(file)) throw Object.assign(new Error("no picture for this event"), { status: 404 });
    this.thumbImages ??= new Map();
    let job = this.thumbImages.get(file);
    if (!job) {
      job = this.queue(stationSn, () => this.stationImage(stationSn, file));
      job.catch(() => this.thumbImages.delete(file));
      this.thumbImages.set(file, job);
      while (this.thumbImages.size > 300) this.thumbImages.delete(this.thumbImages.keys().next().value);
    }
    return job;
  }

  /** One stored image from the station's disk, by its on-station path. */
  async stationImage(stationSn, file, timeoutMs = 15_000) {
    const client = this.getClient();
    const router = client.p2p;
    const station = router.stationKeyOf(stationSn);
    await router.ensureStation(station);
    const session = router.getSessions().get(station);
    if (!session) throw new Error(`no P2P session for ${station}`);
    return await new Promise((resolve, reject) => {
      const timer = setTimeout(() => done(() => reject(new Error("the station sent no image"))), timeoutMs);
      const onImage = ({ file: f, data }) => {
        if (f && f !== file) return;
        done(() => (data?.length ? resolve(data) : reject(new Error("empty image"))));
      };
      const done = (finish) => {
        clearTimeout(timer);
        session.off("image", onImage);
        finish();
      };
      session.on("image", onImage);
      try {
        session.requestImage(file, { accountId: client.adminUserIdOf(station) });
      } catch (e) {
        done(() => reject(e));
      }
    });
  }

  clipFile(sn, id) {
    return path.join(this.cacheDir, `${sn}_${id}.mp4`);
  }

  /** The MP4 for one recording, downloading and wrapping it on first use. Concurrent callers share the job. */
  /** Forget what was read for the last account (sign-out). Downloaded clips stay on disk, served only to an account that has the camera. */
  clear() {
    this.dayCache.clear();
    this.thumbPaths?.clear();
    this.thumbImages?.clear();
  }

  async clip(sn, id) {
    if (!/^\d{10,16}$/.test(id)) throw Object.assign(new Error("bad recording id"), { status: 400 });
    await this.station(sn); // the signed-in account has this camera
    const file = this.clipFile(sn, id);
    if (existsSync(file)) return file;
    const key = `${sn}|${id}`;
    let job = this.clipJobs.get(key);
    if (!job) {
      job = this.fetchClip(sn, id, file).finally(() => this.clipJobs.delete(key));
      this.clipJobs.set(key, job);
    }
    return job;
  }

  async fetchClip(sn, id, file) {
    const stationSn = await this.station(sn);
    const day = id.slice(0, 8);
    let row = (await this.stationDay(stationSn, day)).rows.find((r) => String(r.record_id) === id);
    if (!row) {
      this.dayCache.delete(`${stationSn}|${day}`);
      row = (await this.stationDay(stationSn, day)).rows.find((r) => String(r.record_id) === id);
    }
    if (!row || row.device_sn !== sn || !PATH_RE.test(row.storage_path ?? "")) {
      throw Object.assign(new Error("recording not found"), { status: 404 });
    }
    const t0 = Date.now();
    const rec = await this.queue(stationSn, async () => {
      const station = { ...HB3_STATION, path: () => row.storage_path };
      const { recording, drained } = await this.getClient().p2p.startRecordingDownload(sn, station, {
        recording: id,
        timeoutMs: 180_000,
      });
      try {
        return await recording;
      } finally {
        await drained.catch(() => {});
      }
    });
    const tDl = Date.now() - t0;
    await wrapMp4(rec, file);
    this.logger.log?.(
      `[playback] ${id}: ${(rec.video.length / 1e6).toFixed(1)} MB ${rec.codec} ${rec.frames} frames ${(rec.durationMs / 1000).toFixed(1)} s, download ${tDl} ms, total ${Date.now() - t0} ms`,
    );
    this.prune();
    return file;
  }

  /** Keep the clip cache under its size and age limits (oldest first). */
  prune() {
    try {
      const files = readdirSync(this.cacheDir)
        .filter((f) => f.endsWith(".mp4"))
        .map((f) => {
          const p = path.join(this.cacheDir, f);
          const s = statSync(p);
          return { p, size: s.size, at: s.mtimeMs };
        })
        .sort((a, b) => a.at - b.at);
      let total = files.reduce((n, f) => n + f.size, 0);
      for (const f of files) {
        if (total <= CACHE_MAX_BYTES && Date.now() - f.at < CACHE_MAX_AGE_MS) break;
        rmSync(f.p, { force: true });
        total -= f.size;
      }
    } catch (e) {
      this.logger.warn?.("[playback] prune:", e.message);
    }
  }
}

/** Wrap a RecordingDownload's Annex-B video (+ ADTS audio) in a faststart MP4 without re-encoding. */
async function wrapMp4(rec, file) {
  const base = file.replace(/\.mp4$/, "");
  const vfile = `${base}.${rec.codec === "h265" ? "h265" : "h264"}`;
  const afile = `${base}.aac`;
  const tmp = `${base}.part.mp4`;
  writeFileSync(vfile, rec.video);
  const hasAudio = rec.audio?.length > 0;
  if (hasAudio) writeFileSync(afile, rec.audio);
  const fps = rec.fps > 0 && rec.fps < 61 ? rec.fps.toFixed(3) : "15";
  const args = ["-v", "error", "-y", "-f", rec.codec === "h265" ? "hevc" : "h264", "-r", fps, "-i", vfile];
  if (hasAudio) args.push("-f", "aac", "-i", afile);
  args.push("-map", "0:v");
  if (hasAudio) args.push("-map", "1:a", "-bsf:a", "aac_adtstoasc");
  args.push("-c", "copy", "-tag:v", rec.codec === "h265" ? "hvc1" : "avc1", "-movflags", "+faststart", "-f", "mp4", tmp);
  try {
    await run("ffmpeg", args);
    rmSync(file, { force: true });
    await import("node:fs/promises").then((fs) => fs.rename(tmp, file));
  } finally {
    rmSync(vfile, { force: true });
    rmSync(afile, { force: true });
    rmSync(tmp, { force: true });
  }
}

function run(cmd, args) {
  return new Promise((resolve, reject) => {
    const p = spawn(cmd, args, { stdio: ["ignore", "ignore", "pipe"], windowsHide: true });
    let err = "";
    p.stderr.on("data", (d) => (err += d));
    p.on("error", reject);
    p.on("close", (code) => (code === 0 ? resolve() : reject(new Error(`${cmd} exited ${code}: ${err.trim().slice(0, 300)}`))));
  });
}

function secOfDay(s) {
  const m = /(\d{2}):(\d{2}):(\d{2})$/.exec(s ?? "");
  return m ? Number(m[1]) * 3600 + Number(m[2]) * 60 + Number(m[3]) : 0;
}

function ymd(d) {
  return `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, "0")}${String(d.getDate()).padStart(2, "0")}`;
}
