//! Activity zones: how each model stores them and how a change is written, as eufy's plugins do it (Kotlin
//! `ZoneSpecs.kt`; research/activity-zones.md §3). Pure and unit-tested below.
//!
//! - S4 (T8172): the wide lens in 6476 (`APP_CMD_SET_GUN_ACTIVE_AND_ALARM_ZONE`), the PTZ lens in 6487 (`…BALL…`) with
//!   a list per preset position; both 1350 envelopes (`SetActiveZoneIPCParser`). Their values are only in the
//!   HomeBase's table (`db_bypass_str`), not in the cloud copy.
//! - T8160 and T8600 on a HomeBase: 1204 (`APP_CMD_SET_MDETECTPARAM`, `SetActiveZoneParser1204`), the bare JSON under
//!   outer command 1204 with the plugin's own `account` field (how the host sends a plugin output with no
//!   sub-command: the snooze's params, which carry `account_id`, are exactly its captured frame).
//!
//! Points on the wire are 0–1000 of the lens's picture. eufy rounds a fraction with `round(f × 1000 + 0.5)`, which
//! moves every point by one each time a list is saved; here it is plain rounding, kept to 0–1000 (stations hold 0
//! too: the T8600's list has corners at x = 0), so an untouched zone goes back unchanged.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use crate::api::{ActivityZones, Error, Zone, ZoneLens, ZoneList, ZonePoint};
use crate::bytes::{b64, base64_lenient};
use crate::cloud::CloudParam;
use crate::device_specs::{self as specs, Check, Ctx, Plan, Wire};
use crate::json as j;

pub(crate) const GUN: i32 = 6476;
pub(crate) const BALL: i32 = 6487;
pub(crate) const MDETECT: i32 = 1204;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits { pub max_zones: usize, pub sides: usize, pub per_position: bool }

/// eufy's thing descriptions (`activityzone_config`): hexagons, up to 4 on the S4 (per lens and position), 2 elsewhere.
pub(crate) fn limits(model: &str) -> Option<Limits> {
    match specs::family(model)? {
        specs::S4 => Some(Limits { max_zones: 4, sides: 6, per_position: true }),
        specs::BATTERY | specs::GARAGE => Some(Limits { max_zones: 2, sides: 6, per_position: false }),
        _ => None,
    }
}

// ---- reading ----------------------------------------------------------------------------------------------------

/// The camera's zones from its params (station table over the cloud copy), or None when the model has none.
pub(crate) fn read(model: &str, params: &BTreeMap<i32, String>, from_station: bool) -> Option<ActivityZones> {
    let l = limits(model)?;
    let get = |id: i32| json(params.get(&id).map(String::as_str));
    let lists = if l.per_position {
        let wide = ZoneList { lens: ZoneLens::Wide, position: None, zones: polygons(sensor(get(GUN).as_ref(), 0).and_then(|s| s.get("activezone"))) };
        let mut ptz: Vec<ZoneList> = positions(get(BALL).as_ref()).into_iter().map(|(pos, zones)| ZoneList { lens: ZoneLens::Ptz, position: Some(pos), zones }).collect();
        ptz.sort_by_key(|l| l.position);
        std::iter::once(wide).chain(ptz).collect()
    } else {
        vec![ZoneList { lens: ZoneLens::Wide, position: None, zones: mdetect(get(MDETECT).as_ref()) }]
    };
    Some(ActivityZones { lists, max_zones: l.max_zones, sides: l.sides, per_position: l.per_position, from_station })
}

/// Plain JSON, or base64 of it (the cloud's copy, and the station table's plain 1204), or base64 of that.
pub(crate) fn json(v: Option<&str>) -> Option<Value> {
    let mut t = v?.trim().to_string();
    if t.is_empty() { return None; }
    for _ in 0..3 {
        if t.starts_with('{') || t.starts_with('[') { return j::parse(&t); }
        t = String::from_utf8_lossy(&base64_lenient(&t)?).replace('\0', "").trim().to_string();
    }
    None
}

/// The `list` entry for `sensor` in an S4 zone value (`{list: [{sensor_id, …}]}`); the first one if none says.
fn sensor(v: Option<&Value>, sensor: i32) -> Option<&serde_json::Map<String, Value>> {
    let list = j::arr(v?.get("list"))?;
    list.iter().find(|e| j::i(e.get("sensor_id")) == Some(sensor)).or(list.first())?.as_object()
}

/// 6487's positions: `posZoneList: [{index, activezone: {polygens}}]` → (index, zones).
fn positions(v: Option<&Value>) -> Vec<(i32, Vec<Zone>)> {
    let Some(list) = sensor(v, 1).and_then(|s| j::arr(s.get("posZoneList"))) else { return vec![] };
    list.iter().filter_map(|e| Some((j::i(e.get("index"))?, polygons(e.get("activezone"))))).collect()
}

/// A device point (0–1000) as a fraction of the picture.
fn point(x: f64, y: f64) -> ZonePoint { ZonePoint { x: (x / 1000.0).clamp(0.0, 1.0), y: (y / 1000.0).clamp(0.0, 1.0) } }

/// `{polygens: [{points: [{x, y}…]}…]}` (0–1000) → zones; polygons with fewer than 3 points are left out.
pub(crate) fn polygons(v: Option<&Value>) -> Vec<Zone> {
    let Some(list) = v.and_then(|v| j::arr(v.get("polygens"))) else { return vec![] };
    list.iter()
        .filter_map(|p| {
            let points: Vec<ZonePoint> = j::arr(p.get("points")).map(|a| a.iter().filter_map(|pt| Some(point(j::d(pt.get("x"))?, j::d(pt.get("y"))?))).collect()).unwrap_or_default();
            (points.len() >= 3).then_some(Zone { points })
        })
        .collect()
}

/// 1204 as the station keeps it (`{Normalized, polygens}`) or as the plugin sends it (also `points` rectangles): the
/// polygons, else the rectangles as four-cornered zones.
pub(crate) fn mdetect(v: Option<&Value>) -> Vec<Zone> {
    let polys = polygons(v);
    if !polys.is_empty() { return polys; }
    let Some(rects) = v.and_then(|v| j::arr(v.get("points"))) else { return vec![] };
    rects.iter()
        .filter_map(|r| {
            let (l, t) = (j::d(r.get("LeftPointX"))?, j::d(r.get("LeftPointY"))?);
            let (rr, b) = (j::d(r.get("RightPointX"))?, j::d(r.get("RightPointY"))?);
            Some(Zone { points: vec![point(l, t), point(rr, t), point(rr, b), point(l, b)] })
        })
        .collect()
}

// ---- writing ----------------------------------------------------------------------------------------------------

/// A fraction of the picture as the device's 0–1000 (see the module note on rounding).
pub(crate) fn to_device(f: f64) -> i64 { ((f * 1000.0).round() as i64).clamp(0, 1000) }

fn points(z: &Zone) -> Value {
    j::json!({"points": z.points.iter().map(|p| j::json!({"x": to_device(p.x), "y": to_device(p.y)})).collect::<Vec<_>>()})
}

/// A list as the device's integer points, for comparing what was sent with what the station holds.
type DeviceForm = Vec<Vec<(i64, i64)>>;

fn device_form(zones: &[Zone]) -> DeviceForm { zones.iter().map(|z| z.points.iter().map(|p| (to_device(p.x), to_device(p.y))).collect()).collect() }

/// The editor's checks, as eufy's (`ZoneInfo.addPot`): rectangles or hexagons, all alike, at most `max_zones`.
pub(crate) fn validate(l: &Limits, list: &ZoneList) -> Result<(), Error> {
    let fail = |m: &str| Err(Error::Other(m.to_string()));
    if list.zones.len() > l.max_zones { return Err(Error::Other(format!("at most {} zones", l.max_zones))); }
    if !list.zones.iter().all(|z| z.points.len() == 4 || z.points.len() == 6) { return fail("a zone has 4 or 6 corners"); }
    if list.zones.iter().any(|z| z.points.len() != list.zones[0].points.len()) { return fail("all the zones need the same number of corners"); }
    let inside = |p: &ZonePoint| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y);
    if !list.zones.iter().all(|z| z.points.iter().all(inside)) { return fail("a corner is outside the picture"); }
    let wide = list.lens == ZoneLens::Wide && list.position.is_none();
    if l.per_position {
        if !(wide || list.lens == ZoneLens::Ptz && list.position.unwrap_or(-1) >= 0) { return fail("the PTZ lens's zones need a preset position"); }
    } else if !wide {
        return fail("this camera has one lens");
    }
    Ok(())
}

fn cp(id: i32, value: &str) -> CloudParam { CloudParam { ty: id, value: b64(value.as_bytes()) } }

/// The write for `list`: the frame, the cloud upload and the value the held table gets.
pub(crate) fn plan(c: &Ctx, list: &ZoneList) -> Result<Plan, Error> {
    let l = limits(&c.model).ok_or_else(|| Error::Other(format!("activity zones can't be changed on a {}", c.model)))?;
    validate(&l, list)?;
    let sent = device_form(&list.zones);
    Ok(if l.per_position { s4_plan(c, list, sent) } else { mdetect_plan(c, list, sent) })
}

const EMPTY_BALL: &str = r#"{"list":[{"posZoneList":[],"sensor_id":1}]}"#;

/// S4: the edited lens (or position) alone in the frame; the cloud gets both lenses' whole values, the PTZ one with
/// the edited position replaced or added (`SetActiveZoneIPCParser`). The other lens's value goes only when it is held: an
/// empty stand-in would wipe the cloud's copy of a list that may well exist.
fn s4_plan(c: &Ctx, list: &ZoneList, sent: DeviceForm) -> Plan {
    let polys = j::json!({"polygens": list.zones.iter().map(points).collect::<Vec<_>>()});
    let held = |id: i32| json(c.params.get(&id).map(String::as_str)).map(|v| v.to_string());
    let (gun_held, ball_held) = (held(GUN), held(BALL));
    let ball_now = ball_held.clone().unwrap_or_else(|| EMPTY_BALL.to_string());
    match list.position.filter(|_| list.lens == ZoneLens::Ptz) {
        None => {
            let body = j::json!({"list": [{"sensor_id": 0, "activezone": polys}]});
            let gun = body.to_string();
            let check: Check = Arc::new(move |m: &BTreeMap<i32, String>| {
                device_form(&polygons(sensor(json(m.get(&GUN).map(String::as_str)).as_ref(), 0).and_then(|s| s.get("activezone")))) == sent
            });
            Plan {
                wires: vec![Wire::Payload { cmd: GUN, payload: body, channel: c.channel, m_value3: 0 }],
                cloud: ball_held.iter().map(|b| cp(BALL, b)).chain([cp(GUN, &gun)]).collect(),
                table: vec![(GUN, gun)],
                check: Some(check),
            }
        }
        Some(pos) => {
            let body = j::json!({"list": [{"sensor_id": 1, "posZoneList": [{"index": pos, "activezone": polys.clone()}]}]});
            let ball = with_position(&ball_now, pos, polys).to_string();
            let check: Check = Arc::new(move |m: &BTreeMap<i32, String>| {
                let held = positions(json(m.get(&BALL).map(String::as_str)).as_ref()).into_iter().find(|(p, _)| *p == pos).map(|(_, z)| z).unwrap_or_default();
                device_form(&held) == sent
            });
            Plan {
                wires: vec![Wire::Payload { cmd: BALL, payload: body, channel: c.channel, m_value3: 0 }],
                cloud: [cp(BALL, &ball)].into_iter().chain(gun_held.iter().map(|g| cp(GUN, g))).collect(),
                table: vec![(BALL, ball)],
                check: Some(check),
            }
        }
    }
}

/// 6487's value with position `pos`'s `activezone` replaced (or the position added); the rest kept as it is.
pub(crate) fn with_position(ball_now: &str, pos: i32, activezone: Value) -> Value {
    let mut root = match j::parse(ball_now) { Some(Value::Object(o)) => o, _ => serde_json::Map::new() };
    let mut list = j::arr(root.get("list")).cloned().unwrap_or_default();
    let at = match list.iter().position(|e| j::i(e.get("sensor_id")) == Some(1)) {
        Some(i) => i,
        None => {
            list.push(j::json!({"posZoneList": [], "sensor_id": 1}));
            list.len() - 1
        }
    };
    if let Some(sensor) = list[at].as_object_mut() {
        let mut pos_list = j::arr(sensor.get("posZoneList")).cloned().unwrap_or_default();
        match pos_list.iter_mut().find(|e| j::i(e.get("index")) == Some(pos)).and_then(Value::as_object_mut) {
            Some(e) => { e.insert("activezone".into(), activezone); }
            None => pos_list.push(j::json!({"index": pos, "activezone": activezone})),
        }
        sensor.insert("posZoneList".into(), Value::Array(pos_list));
    }
    root.insert("list".into(), Value::Array(list));
    Value::Object(root)
}

/// T8160 / T8600: `ZoneInfo` as the plugin builds it: `{account, DetSensitivity: 0, MoveDetStatus, Normalized: 0,
/// zonecount, polygens, points: [the four-cornered polygons as rectangles]}` (`Normalized` stays 0 although the points
/// are 0–1000: what the plugin sends). Cloud 1204 = base64 of the same.
fn mdetect_plan(c: &Ctx, list: &ZoneList, sent: DeviceForm) -> Plan {
    let rects: Vec<Value> = sent.iter().filter(|pts| pts.len() == 4).map(|pts| {
        let (xs, ys) = (pts.iter().map(|p| p.0), pts.iter().map(|p| p.1));
        j::json!({"LeftPointX": xs.clone().min(), "LeftPointY": ys.clone().min(), "RightPointX": xs.max(), "RightPointY": ys.max()})
    }).collect();
    let fields = j::json!({
        "DetSensitivity": 0,
        "MoveDetStatus": if list.zones.is_empty() { 0 } else { 1 },
        "Normalized": 0,
        "zonecount": list.zones.len(),
        "polygens": list.zones.iter().map(points).collect::<Vec<_>>(),
        "points": rects,
    });
    let mut upload = serde_json::Map::new();
    if let Some(a) = &c.account { upload.insert("account".into(), j::json!(a)); }
    if let Some(f) = fields.as_object() { upload.extend(f.clone()); }
    let text = fields.to_string();
    let check: Check = Arc::new(move |m: &BTreeMap<i32, String>| device_form(&mdetect(json(m.get(&MDETECT).map(String::as_str)).as_ref())) == sent);
    Plan {
        wires: vec![Wire::Json { cmd: MDETECT as u16, fields, channel: c.channel, account_key: "account" }],
        cloud: vec![cp(MDETECT, &Value::Object(upload).to_string())],
        table: vec![(MDETECT, text)],
        check: Some(check),
    }
}

#[cfg(test)]
mod tests {
    //! Reading the stored values and what a write sends (built only: nothing here talks to a device).
    use super::*;

    // Values in the shapes the HomeBase keeps them (research/activity-zones.md §3), as the station table hands them
    // over after its own base64 is opened (`station_table::decode_bypass`) or, for 1204, still base64 once.
    const GUN_V: &str = r#"{"list":[{"activezone":{"polygens":[{"points":[{"x":1,"y":495},{"x":960,"y":500},{"x":1000,"y":637},{"x":995,"y":1000},{"x":2,"y":1000},{"x":2,"y":711}]}]},"sensor_id":0}]}"#;
    const BALL_V: &str = r#"{"list":[{"posZoneList":[{"activezone":{"polygens":[{"points":[{"x":1,"y":378},{"x":435,"y":152},{"x":999,"y":483},{"x":1000,"y":999},{"x":2,"y":1000},{"x":2,"y":681}]}]},"index":0}],"sensor_id":1}]}"#;
    const MDETECT_V: &str = r#"{"Normalized":1,"polygens":[{"points":[{"x":44,"y":22},{"x":703,"y":22},{"x":1000,"y":22},{"x":1000,"y":985},{"x":39,"y":985},{"x":188,"y":363}]}]}"#;

    fn b64s(s: &str) -> String { b64(s.as_bytes()) }
    fn unb64(s: &str) -> String { String::from_utf8(base64_lenient(s).unwrap()).unwrap() }
    fn params(pairs: &[(i32, &str)]) -> BTreeMap<i32, String> { pairs.iter().map(|(k, v)| (*k, v.to_string())).collect() }
    fn ctx(model: &str, ch: i32, p: &[(i32, &str)], account: Option<&str>) -> Ctx {
        Ctx { model: model.into(), channel: ch, now_sec: 0, params: params(p), account: account.map(str::to_string) }
    }
    fn keys(z: &ActivityZones) -> Vec<String> { z.lists.iter().map(ZoneList::key).collect() }
    fn jv(s: &str) -> Option<Value> { json(Some(s)) }
    fn held(p: &Plan, id: i32) -> String { p.table.iter().find(|(i, _)| *i == id).map(|(_, v)| v.clone()).unwrap() }
    fn check(p: &Plan, m: &[(i32, &str)]) -> bool { (p.check.as_ref().unwrap())(&params(m)) }
    fn pt(x: f64, y: f64) -> ZonePoint { ZonePoint { x, y } }
    fn list(lens: ZoneLens, position: Option<i32>, zones: Vec<Zone>) -> ZoneList { ZoneList { lens, position, zones } }
    fn hexagon(cx: f64, cy: f64, r: f64) -> Zone {
        Zone { points: (0..6).map(|k| { let a = std::f64::consts::PI / 3.0 * k as f64; pt(cx + r * a.cos(), cy + r * a.sin()) }).collect() }
    }
    fn rect() -> Zone { Zone { points: vec![pt(0.1, 0.1), pt(0.5, 0.1), pt(0.5, 0.4), pt(0.1, 0.4)] } }

    #[test]
    fn s4_reads() {
        let z = read("T8172", &params(&[(6476, GUN_V), (6487, BALL_V)]), true).unwrap();
        assert_eq!(keys(&z), ["0", "1:0"]);
        assert_eq!(z.max_zones, 4);
        assert!(z.per_position);
        let wide = z.list(ZoneLens::Wide, None).zones;
        assert_eq!(wide.len(), 1);
        assert_eq!(wide[0].points[0], pt(0.001, 0.495));
        assert_eq!(wide[0].points[2], pt(1.0, 0.637));
        let ptz = z.list(ZoneLens::Ptz, Some(0)).zones;
        assert_eq!((ptz.len(), ptz[0].points.len()), (1, 6));
        assert!(z.list(ZoneLens::Ptz, Some(2)).zones.is_empty());
    }

    #[test]
    fn s4_reads_nothing_stored() {
        let z = read("T8172", &BTreeMap::new(), false).unwrap();
        assert_eq!(keys(&z), ["0"]);
        assert!(z.lists[0].zones.is_empty());
    }

    #[test]
    fn battery_reads_both_forms() {
        // The station's plain param is base64 of the short stored form.
        let z = read("T8160", &params(&[(1204, &b64s(MDETECT_V))]), true).unwrap();
        assert_eq!(z.max_zones, 2);
        assert!(!z.per_position);
        assert_eq!(z.lists.len(), 1);
        assert_eq!(z.lists[0].zones.len(), 1);
        assert_eq!(z.lists[0].zones[0].points[0], pt(0.044, 0.022));
        // The form the plugin sends (and uploads), with rectangles beside the polygons.
        let sent = r#"{"account":"a","DetSensitivity":0,"MoveDetStatus":1,"Normalized":0,"zonecount":1,"polygens":[{"points":[{"x":100,"y":100},{"x":500,"y":100},{"x":500,"y":400},{"x":100,"y":400}]}],"points":[{"LeftPointX":100,"LeftPointY":100,"RightPointX":500,"RightPointY":400}]}"#;
        assert_eq!(read("T8600", &params(&[(1204, sent)]), true).unwrap().lists[0].zones[0].points.len(), 4);
        // Only rectangles: read as four-cornered zones.
        let rects = r#"{"points":[{"LeftPointX":100,"LeftPointY":200,"RightPointX":300,"RightPointY":400}]}"#;
        assert_eq!(mdetect(jv(rects).as_ref())[0].points, [pt(0.1, 0.2), pt(0.3, 0.2), pt(0.3, 0.4), pt(0.1, 0.4)]);
        // Empty: the whole picture is watched.
        assert!(read("T8160", &params(&[(1204, "")]), true).unwrap().lists[0].zones.is_empty());
        assert_eq!(read("T8506", &params(&[(1204, MDETECT_V)]), true), None);
    }

    #[test]
    fn rounding() {
        assert_eq!(to_device(0.0), 0);
        assert_eq!(to_device(0.001), 1);
        assert_eq!(to_device(0.5), 500);
        assert_eq!(to_device(1.0), 1000);
        // Read and written back unchanged (eufy's own rounding moves each point by one per save).
        let z = read("T8172", &params(&[(6476, GUN_V)]), true).unwrap().lists[0].clone();
        let p = plan(&ctx("T8172", 6, &[(6476, GUN_V)], None), &z).unwrap();
        assert!(check(&p, &[(6476, GUN_V)]));
    }

    #[test]
    fn s4_wide_write() {
        let c = ctx("T8172", 6, &[(6476, GUN_V), (6487, BALL_V)], None);
        let p = plan(&c, &list(ZoneLens::Wide, None, vec![hexagon(0.5, 0.5, 0.2)])).unwrap();
        assert_eq!(p.wires.len(), 1);
        let Wire::Payload { cmd, payload, channel, .. } = &p.wires[0] else { panic!("not a 1350 payload") };
        assert_eq!((*cmd, *channel), (6476, 6));
        let sent = payload.to_string();
        assert!(sent.starts_with(r#"{"list":[{"sensor_id":0,"activezone":{"polygens":[{"points":[{"x":700,"y":500},{"x":600,"y":673}"#), "{sent}");
        // The cloud gets both lenses' values: the PTZ one as it was, the wide one as sent.
        assert_eq!(p.cloud.iter().map(|c| c.ty).collect::<Vec<_>>(), [6487, 6476]);
        assert_eq!(jv(BALL_V), jv(&unb64(&p.cloud[0].value)));
        assert_eq!(jv(&sent), jv(&unb64(&p.cloud[1].value)));
        assert_eq!(jv(&sent), jv(&held(&p, 6476)));
        // Confirmed by a table that holds the same points (the station's own key order).
        assert!(!check(&p, &[(6476, GUN_V)]));
        let stored = r#"{"list":[{"activezone":{"polygens":[{"points":[{"x":700,"y":500},{"x":600,"y":673},{"x":400,"y":673},{"x":300,"y":500},{"x":400,"y":327},{"x":600,"y":327}]}]},"sensor_id":0}]}"#;
        assert!(check(&p, &[(6476, &b64s(stored))]));
    }

    #[test]
    fn s4_position_write() {
        let c = ctx("T8172", 6, &[(6476, GUN_V), (6487, BALL_V)], None);
        let p = plan(&c, &list(ZoneLens::Ptz, Some(2), vec![hexagon(0.3, 0.3, 0.1)])).unwrap();
        let Wire::Payload { cmd, payload, .. } = &p.wires[0] else { panic!("not a 1350 payload") };
        assert_eq!(*cmd, 6487);
        assert!(payload.to_string().starts_with(r#"{"list":[{"sensor_id":1,"posZoneList":[{"index":2,"activezone":{"polygens":[{"points":["#));
        // Position 0 is kept; position 2 added.
        let ball = held(&p, 6487);
        assert_eq!(keys(&read("T8172", &params(&[(6487, &ball)]), true).unwrap()), ["0", "1:0", "1:2"]);
        assert_eq!(jv(&ball), jv(&unb64(&p.cloud[0].value)));
        assert_eq!(jv(GUN_V), jv(&unb64(&p.cloud[1].value)));
        assert!(check(&p, &[(6487, &ball)]));
        // Clearing position 0 keeps its entry, empty.
        let cleared = plan(&c, &list(ZoneLens::Ptz, Some(0), vec![])).unwrap();
        let after = read("T8172", &params(&[(6487, &held(&cleared, 6487))]), true).unwrap();
        assert_eq!(keys(&after), ["0", "1:0"]);
        assert!(after.list(ZoneLens::Ptz, Some(0)).zones.is_empty());
        // With nothing stored yet.
        let fresh = plan(&ctx("T8172", 6, &[], None), &list(ZoneLens::Ptz, Some(1), vec![hexagon(0.5, 0.5, 0.1)])).unwrap();
        assert_eq!(keys(&read("T8172", &params(&[(6487, &held(&fresh, 6487))]), true).unwrap()), ["0", "1:1"]);
    }

    #[test]
    fn battery_write() {
        let c = ctx("T8160", 3, &[(1204, &b64s(MDETECT_V))], Some("acc"));
        let p = plan(&c, &list(ZoneLens::Wide, None, vec![rect()])).unwrap();
        let Wire::Json { cmd, fields, channel, account_key } = &p.wires[0] else { panic!("not bare JSON") };
        assert_eq!((*cmd, *channel, *account_key), (1204, 3, "account"));
        assert_eq!(
            fields.to_string(),
            r#"{"DetSensitivity":0,"MoveDetStatus":1,"Normalized":0,"zonecount":1,"polygens":[{"points":[{"x":100,"y":100},{"x":500,"y":100},{"x":500,"y":400},{"x":100,"y":400}]}],"points":[{"LeftPointX":100,"LeftPointY":100,"RightPointX":500,"RightPointY":400}]}"#,
        );
        assert_eq!(p.cloud.len(), 1);
        assert!(unb64(&p.cloud[0].value).starts_with(r#"{"account":"acc","DetSensitivity":0,"#));
        assert!(check(&p, &[(1204, &b64s(r#"{"Normalized":1,"polygens":[{"points":[{"x":100,"y":100},{"x":500,"y":100},{"x":500,"y":400},{"x":100,"y":400}]}]}"#))]));
        // No zones: the whole picture.
        let none = plan(&c, &list(ZoneLens::Wide, None, vec![])).unwrap();
        let Wire::Json { fields, .. } = &none.wires[0] else { panic!("not bare JSON") };
        assert_eq!(fields.to_string(), r#"{"DetSensitivity":0,"MoveDetStatus":0,"Normalized":0,"zonecount":0,"polygens":[],"points":[]}"#);
        assert!(check(&none, &[(1204, "")]));
    }

    #[test]
    fn limits_are_kept() {
        let c = ctx("T8160", 3, &[], None);
        assert!(plan(&c, &list(ZoneLens::Wide, None, vec![hexagon(0.5, 0.5, 0.1); 3])).is_err());
        assert!(plan(&c, &list(ZoneLens::Wide, None, vec![Zone { points: vec![pt(0.1, 0.1), pt(0.2, 0.1), pt(0.2, 0.2)] }])).is_err());
        assert!(plan(&c, &list(ZoneLens::Ptz, Some(0), vec![])).is_err());
        assert!(plan(&ctx("T8172", 6, &[], None), &list(ZoneLens::Ptz, None, vec![])).is_err());
        assert!(plan(&c, &list(ZoneLens::Wide, None, vec![rect(), hexagon(0.5, 0.5, 0.1)])).is_err());
        let Err(Error::Other(e)) = plan(&ctx("T8506", 0, &[], None), &list(ZoneLens::Wide, None, vec![])) else { panic!("a lock has no zones") };
        assert!(e.contains("can't be changed"), "{e}");
    }
}
