// The HomeBase's own param table: a 1103 (CAMERA_INFO) frame a HomeBase sends on every P2P session once the level-2
// key is up, answering the SDK's table query (`ff00000087030000` under outer command 1103 on channel 0, read-only;
// research/probes-2.md Q9). A port of the Android core's StationTable.kt.
//
//   {params: [{dev_type, param_type, param_value}],                  // dev_type = the camera's channel; 255 = the HomeBase
//    db_bypass_str: [{channel, device_sn, param_type, param_value}],  // param_value base64 (twice for 6476, 6487, 9269 …)
//    main_sw_version, sec_sw_version, hb_bind_type, app_cloud_encrypt}
//
// The SDK keeps only `params` (its `channelReport`); the S4's zone values are only in `db_bypass_str`, so the server
// keeps the whole table itself. `params` values are plain text; `db_bypass_str` values are decoded here (base64, and
// once more when the text is itself base64 of JSON). A bypass entry wins over a plain one for the same (channel,
// param).

/** The SDK's own table query body (`STATION_TABLE_QUERY`), sent under outer command 1103 on channel 0. */
export const STATION_TABLE_QUERY = Buffer.from("ff00000087030000", "hex");
export const CAMERA_INFO = 1103;

const B64 = /^[A-Za-z0-9+/]+=*$/;

/** Base64 text → its plain text; again when that is base64 of JSON (9269, 2730 …). Left as is if not base64. */
export function decodeBypass(raw) {
  let t = String(raw).trim();
  for (let round = 0; round < 2; round++) {
    if (!t || t.startsWith("{") || t.startsWith("[")) break;
    if (!/^[A-Za-z0-9+/=_-]+$/.test(t)) break;
    if (round === 1 && !(t.length % 4 === 0 && B64.test(t))) break;
    const dec = Buffer.from(t, "base64").toString("utf8");
    if (!dec || /[\u0000-\u0008\u000b\u000c\u000e-\u001f�]/.test(dec)) break;
    // Only take the second round when it opens up JSON (a plain "1234" is valid base64 too).
    if (round === 1 && !/^\s*[{[]/.test(dec)) break;
    t = dec.trim();
  }
  return t;
}

const text = (v) => (v == null ? null : typeof v === "object" ? JSON.stringify(v) : String(v));
const intOf = (v) => {
  const n = typeof v === "number" ? v : typeof v === "string" && v.trim() !== "" ? Number(v) : NaN;
  return Number.isInteger(n) ? n : null;
};

/** The table from a 1103 frame's JSON as channel → {param id: text}, or null when it isn't one (no `params` list). */
export function parseStationTable(json) {
  if (!json || typeof json !== "object" || !Array.isArray(json.params)) return null;
  const out = new Map();
  const put = (ch, type, value) => {
    if (!out.has(ch)) out.set(ch, {});
    out.get(ch)[type] = value;
  };
  for (const e of json.params) {
    const ch = intOf(e?.dev_type);
    const type = intOf(e?.param_type);
    const value = text(e?.param_value);
    if (ch != null && type != null && value != null) put(ch, type, value);
  }
  for (const e of Array.isArray(json.db_bypass_str) ? json.db_bypass_str : []) {
    const ch = intOf(e?.channel);
    const type = intOf(e?.param_type);
    const raw = text(e?.param_value);
    if (ch != null && type != null && raw != null) put(ch, type, decodeBypass(raw));
  }
  return out;
}

/**
 * The last param table each station sent (by station serial), with the values our own confirmed writes changed.
 * `noteFrame` keeps every table the station sessions carry (the SDK asks for one at each session start).
 */
export class StationTables {
  #tables = new Map();
  #waiters = new Set();

  get(stationSn) {
    return this.#tables.get(stationSn) ?? null;
  }

  put(stationSn, table) {
    this.#tables.set(stationSn, table);
    for (const w of this.#waiters) if (w.stationSn === stationSn) w.resolve(table);
  }

  /** Note a value the station confirmed (shown until the next table arrives). */
  update(stationSn, channel, param, value) {
    const t = this.#tables.get(stationSn);
    if (!t) return;
    t.set(channel, { ...t.get(channel), [param]: value });
  }

  /** The next table from `stationSn` within `ms` (null if none came): call before asking for one. */
  next(stationSn, ms) {
    let w;
    const job = new Promise((resolve) => {
      const timer = setTimeout(() => done(null), ms);
      const done = (t) => {
        clearTimeout(timer);
        this.#waiters.delete(w);
        resolve(t);
      };
      w = { stationSn, resolve: done };
      this.#waiters.add(w);
    });
    return job;
  }

  /** Keep the table if `f` (a frame from the SDK's `p2p` event, which names its station) carries one. */
  noteFrame(f) {
    if (f?.commandId !== CAMERA_INFO || !f.stationSn) return;
    const t = parseStationTable(f.json);
    if (t) this.put(f.stationSn, t);
  }

  clear() {
    this.#tables.clear();
  }
}
