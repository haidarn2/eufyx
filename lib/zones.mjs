// Activity zones: how each model stores them and how a change is written, as eufy's plugins do it
// (research/activity-zones.md §3). A port of the Android core's ZoneSpecs.kt; pure, no I/O.
//
// - S4 (T8172): the wide lens in 6476 (`APP_CMD_SET_GUN_ACTIVE_AND_ALARM_ZONE`), the PTZ lens in 6487 (`…BALL…`) with
//   a list per preset position; both 1350 envelopes (`SetActiveZoneIPCParser`). Their values are only in the
//   HomeBase's param table (`db_bypass_str`, see lib/station-table.mjs), not in the cloud copy.
// - T8160 and T8600 on a HomeBase: 1204 (`APP_CMD_SET_MDETECTPARAM`, `SetActiveZoneParser1204`), the bare JSON under
//   outer command 1204 with the plugin's own `account` field (no added `account_id`).
//
// The model handed to the page: `{lists: [{lens, position, zones: [{points: [{x, y}]}]}], maxZones, sides,
// perPosition, fromStation}`, points as fractions 0–1 of one lens's picture (x right, y down). Lens 0 is the wide (or
// only) lens, 1 the S4's PTZ lens, whose lists carry the preset position (0-based); the others have position null.
//
// Points on the wire are 0–1000 of the lens's picture. eufy rounds a fraction with `round(f × 1000 + 0.5)`, which
// moves every point by one each time a list is saved; here it is plain rounding, kept to 0–1000 (stations hold 0 too:
// the T8600's list has corners at x = 0), so an untouched zone goes back unchanged.

export const GUN = 6476;
export const BALL = 6487;
export const MDETECT = 1204;
export const WIDE = 0;
export const PTZ = 1;

/** eufy's thing descriptions (`activityzone_config`): hexagons, up to 4 on the S4 (per lens and position), 2 elsewhere. */
export function zoneLimits(model) {
  const m = String(model ?? "").trim().toUpperCase();
  if (m.startsWith("T8172")) return { maxZones: 4, sides: 6, perPosition: true };
  if (m.startsWith("T8160") || m.startsWith("T8600")) return { maxZones: 2, sides: 6, perPosition: false };
  return null;
}

// ---- reading ---------------------------------------------------------------------------------------------------

/** A JSON value as a number (numbers and numeric text), else null. */
const num = (v) => {
  if (typeof v === "number") return Number.isFinite(v) ? v : null;
  if (typeof v === "string" && v.trim() !== "" && Number.isFinite(Number(v))) return Number(v);
  return null;
};
const int = (v) => (num(v) == null ? null : Math.trunc(num(v)));
const arr = (v) => (Array.isArray(v) ? v : []);
const clamp01 = (v) => Math.min(1, Math.max(0, v));

/** Plain JSON, or base64 of it (the cloud's copy, and the station table's plain 1204), or base64 of that; else null. */
export function zoneJson(v) {
  if (v != null && typeof v === "object") return v;
  let t = typeof v === "string" ? v.trim() : "";
  if (!t) return null;
  for (let round = 0; round < 3; round++) {
    if (t.startsWith("{") || t.startsWith("[")) {
      try {
        return JSON.parse(t);
      } catch {
        return null;
      }
    }
    t = Buffer.from(t, "base64").toString("utf8").replaceAll("\u0000", "").trim();
    if (!t) return null;
  }
  return null;
}

/** The `list` entry for `sensor` in an S4 zone value (`{list: [{sensor_id, …}]}`); the first one if none says. */
function sensorOf(v, sensor) {
  const list = v?.list;
  if (!Array.isArray(list)) return null;
  return list.find((e) => int(e?.sensor_id) === sensor) ?? list[0] ?? null;
}

/** 6487's positions: `posZoneList: [{index, activezone: {polygens}}]` → [[index, zones]]. */
function positionsOf(v) {
  return arr(sensorOf(v, 1)?.posZoneList).filter((e) => int(e?.index) != null).map((e) => [int(e.index), polygons(e.activezone)]);
}

/** `{polygens: [{points: [{x, y}…]}…]}` (0–1000) → zones; polygons with fewer than 3 points are left out. */
export function polygons(v) {
  return arr(v?.polygens).flatMap((p) => {
    const points = arr(p?.points).flatMap((pt) => {
      const x = num(pt?.x);
      const y = num(pt?.y);
      return x == null || y == null ? [] : [{ x: clamp01(x / 1000), y: clamp01(y / 1000) }];
    });
    return points.length >= 3 ? [{ points }] : [];
  });
}

/**
 * 1204 as the station keeps it (`{Normalized, polygens}`) or as the plugin sends it (also `points` rectangles):
 * the polygons, else the rectangles as four-cornered zones.
 */
export function mdetectZones(v) {
  const polys = polygons(v);
  if (polys.length) return polys;
  return arr(v?.points).flatMap((r) => {
    const [l, t, rr, b] = [num(r?.LeftPointX), num(r?.LeftPointY), num(r?.RightPointX), num(r?.RightPointY)];
    if (l == null || t == null || rr == null || b == null) return [];
    const p = (x, y) => ({ x: clamp01(x / 1000), y: clamp01(y / 1000) });
    return [{ points: [p(l, t), p(rr, t), p(rr, b), p(l, b)] }];
  });
}

/**
 * The camera's zones from its params (`{id: text}`, the station table's over the cloud copy), or null when the
 * model has none. The S4's wide list comes first, then the PTZ positions that hold a list, by position.
 */
export function readZones(model, params, fromStation) {
  const l = zoneLimits(model);
  if (!l) return null;
  let lists;
  if (l.perPosition) {
    const wide = { lens: WIDE, position: null, zones: polygons(sensorOf(zoneJson(params[GUN]), 0)?.activezone) };
    const ptz = positionsOf(zoneJson(params[BALL])).map(([position, zones]) => ({ lens: PTZ, position, zones })).sort((a, b) => a.position - b.position);
    lists = [wide, ...ptz];
  } else {
    lists = [{ lens: WIDE, position: null, zones: mdetectZones(zoneJson(params[MDETECT])) }];
  }
  return { lists, maxZones: l.maxZones, sides: l.sides, perPosition: l.perPosition, fromStation };
}

// ---- writing ---------------------------------------------------------------------------------------------------

/** A fraction of the picture as the device's 0–1000 (see the note at the top on rounding). */
export const toDevice = (f) => Math.min(1000, Math.max(0, Math.round(f * 1000)));

const devicePoints = (z) => ({ points: z.points.map((p) => ({ x: toDevice(p.x), y: toDevice(p.y) })) });

/** A list as the device's integer points, as text: for comparing what was sent with what the station holds. */
const deviceForm = (zones) => JSON.stringify(zones.map((z) => z.points.map((p) => [toDevice(p.x), toDevice(p.y)])));

/** The editor's checks, as eufy's (`ZoneInfo.addPot`): rectangles or hexagons, all alike, at most `maxZones`. Throws. */
export function validateZones(l, list) {
  const zones = list.zones;
  const inside = (v) => typeof v === "number" && v >= 0 && v <= 1;
  if (zones.length > l.maxZones) throw new Error(`at most ${l.maxZones} zones`);
  if (!zones.every((z) => z.points.length === 4 || z.points.length === 6)) throw new Error("a zone has 4 or 6 corners");
  if (new Set(zones.map((z) => z.points.length)).size > 1) throw new Error("all the zones need the same number of corners");
  if (!zones.every((z) => z.points.every((p) => inside(p.x) && inside(p.y)))) throw new Error("a corner is outside the picture");
  if (l.perPosition) {
    const ok = (list.lens === WIDE && list.position == null) || (list.lens === PTZ && Number.isInteger(list.position) && list.position >= 0);
    if (!ok) throw new Error("the PTZ lens's zones need a preset position");
  } else if (!(list.lens === WIDE && list.position == null)) {
    throw new Error("this camera has one lens");
  }
}

const b64 = (text) => Buffer.from(text, "utf8").toString("base64");
const EMPTY_BALL = '{"list":[{"posZoneList":[],"sensor_id":1}]}';

/**
 * The write for `list` (`{lens, position, zones}`) given `ctx` (`{model, channel, params, account}`; `account` the
 * admin user id that 1204's upload carries): `{wire, cloud: [[param, text]], table: {param: text}, check}`. `wire` is
 * either an SDK `set-payload` command or `{kind: "json-raw", cmd, fields, channel, accountKey}` (bare JSON with the
 * session's account id under `accountKey`); `cloud` is uploaded after it; `table` is what the held station table
 * gets; `check(params)` tells from a fresh table whether the write took (the station keeps zones in another form
 * than the one sent). Throws when the list is not one the camera takes.
 */
export function zonePlan(ctx, list) {
  const l = zoneLimits(ctx.model);
  if (!l) throw new Error(`activity zones can't be changed on a ${ctx.model}`);
  validateZones(l, list);
  const sent = deviceForm(list.zones);
  return l.perPosition ? s4Plan(ctx, list, sent) : mdetectPlan(ctx, list, sent);
}

/**
 * S4: the edited lens (or position) alone in the frame; the cloud gets both lenses' whole values, the PTZ one with
 * the edited position replaced or added (`SetActiveZoneIPCParser`). The other lens's value goes only when it is held: an
 * empty stand-in would wipe the cloud's copy of a list that may well exist.
 */
function s4Plan(ctx, list, sent) {
  const polys = { polygens: list.zones.map(devicePoints) };
  const held = (id) => {
    const v = zoneJson(ctx.params?.[id]);
    return v ? JSON.stringify(v) : null;
  };
  const gunHeld = held(GUN);
  const ballHeld = held(BALL);
  const wire = (cmd, payload) => ({ kind: "set-payload", cmd, payload, channel: ctx.channel, mValue3: 0, form: "auto" });
  if (list.lens === WIDE) {
    const payload = { list: [{ sensor_id: 0, activezone: polys }] };
    const gun = JSON.stringify(payload);
    return {
      wire: wire(GUN, payload),
      cloud: [...(ballHeld ? [[BALL, b64(ballHeld)]] : []), [GUN, b64(gun)]],
      table: { [GUN]: gun },
      check: (m) => deviceForm(polygons(sensorOf(zoneJson(m[GUN]), 0)?.activezone)) === sent,
    };
  }
  const pos = list.position;
  const payload = { list: [{ sensor_id: 1, posZoneList: [{ index: pos, activezone: polys }] }] };
  const ball = JSON.stringify(withPosition(ballHeld ?? EMPTY_BALL, pos, polys));
  return {
    wire: wire(BALL, payload),
    cloud: [[BALL, b64(ball)], ...(gunHeld ? [[GUN, b64(gunHeld)]] : [])],
    table: { [BALL]: ball },
    check: (m) => deviceForm(positionsOf(zoneJson(m[BALL])).find(([p]) => p === pos)?.[1] ?? []) === sent,
  };
}

/** 6487's value with position `pos`'s `activezone` replaced (or the position added); the rest kept as it is. */
export function withPosition(ballNow, pos, activezone) {
  let root;
  try {
    root = JSON.parse(ballNow);
  } catch {}
  if (!root || typeof root !== "object" || Array.isArray(root)) root = JSON.parse(EMPTY_BALL);
  const list = Array.isArray(root.list) ? [...root.list] : [];
  let at = list.findIndex((e) => int(e?.sensor_id) === 1);
  if (at < 0) {
    list.push({ posZoneList: [], sensor_id: 1 });
    at = list.length - 1;
  }
  const sensor = list[at];
  const posList = Array.isArray(sensor.posZoneList) ? [...sensor.posZoneList] : [];
  const i = posList.findIndex((e) => int(e?.index) === pos);
  if (i >= 0) posList[i] = { ...posList[i], activezone };
  else posList.push({ index: pos, activezone });
  list[at] = { ...sensor, posZoneList: posList };
  return { ...root, list };
}

/**
 * T8160 / T8600: `ZoneInfo` as the plugin builds it: `{account, DetSensitivity: 0, MoveDetStatus, Normalized: 0,
 * zonecount, polygens, points: [the four-cornered polygons as rectangles]}` (`Normalized` stays 0 although the
 * points are 0–1000: what the plugin sends). Cloud 1204 = base64 of the same.
 */
function mdetectPlan(ctx, list, sent) {
  const polys = list.zones.map(devicePoints);
  const rects = polys.filter((z) => z.points.length === 4).map(({ points }) => {
    const xs = points.map((p) => p.x);
    const ys = points.map((p) => p.y);
    return { LeftPointX: Math.min(...xs), LeftPointY: Math.min(...ys), RightPointX: Math.max(...xs), RightPointY: Math.max(...ys) };
  });
  const fields = {
    DetSensitivity: 0,
    MoveDetStatus: list.zones.length ? 1 : 0,
    Normalized: 0,
    zonecount: list.zones.length,
    polygens: polys,
    points: rects,
  };
  const upload = JSON.stringify(ctx.account != null ? { account: ctx.account, ...fields } : fields);
  return {
    wire: { kind: "json-raw", cmd: MDETECT, fields, channel: ctx.channel, accountKey: "account" },
    cloud: [[MDETECT, b64(upload)]],
    table: { [MDETECT]: JSON.stringify(fields) },
    check: (m) => deviceForm(mdetectZones(zoneJson(m[MDETECT]))) === sent,
  };
}
