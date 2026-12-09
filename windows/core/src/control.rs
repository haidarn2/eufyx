//! Camera commands on the station's control session (Kotlin `Control.kt`; HomeBase 3: level-2 sealed).
//!
//! PTZ (SDK `PTZ_CMD`; server.mjs for aim/presets):
//!  - move: 1700 / 6030 `{cmd_type:1, rotate_type: left 1 | right 2 | up 3 | down 4, zoom:1}`
//!  - zoom: 1350 / 6203 `{x:0, y:0, w:0, h:0, offset:false, orgZoom:0, dstZoom}` (mValue3 0)
//!  - preview (move to a preset without touching it): 1700 / 6035 `{value: id}`. NEVER 6032 "goto": on the S4 its
//!    frame is the save frame and overwrites the slot. 6032 is only sent as an explicit save (SavePreset: 6097
//!    thumbnail, then 6032), on the user's explicit request.
//!  - home: the preset list (1700 / 6034 `{value:0}` → notify `{points:[…]}`), the `isdefault` slot (else the first
//!    enabled), then preview.
//!  - aim: 1350 / 6475 `{func:1, id:0, x, y, w:0, h:0, camera_id:0}` on the wide lens, after server.mjs's measured
//!    landing-error correction for the S4.
//!  - preset delete 1700 / 6033 `{value}`; set home 1350 / 6242 `{index, settingstate:0}`; preset picture 1700 / 6097
//!    `{value}` → notify `{data: base64 JPEG, index}` (read; eufy's GetPresetPositionPicParser).
//!  - turn speed 1700 / 6015 `{value: 1|3|5}`; auto-tracking 1700 / 6016 `{value}`; bullet→PTZ linkage 1350 / 6474
//!    `{enable}`; calibrate 1350 / 6251 `{res:0}` → notify 6251 with `error_info` -503 when done (server.mjs, all
//!    hardware-verified there).
//!  - auto-cruise 1700 / 6031 `{value}`; play the cruise route once 1700 / 6038 `{curise_type:9}`; 360° look-around
//!    1700 / 6038 `{curise_type:10}`; return to the default angle 1700 / 6093 `{value}` and its idle time 1700 / 6094
//!    `{value: seconds}` (research/eufy-app-features.md 3.5). Unverified on the S4: eufy's T8172 plugin registers no
//!    default-angle or play-route parser (only the 360° look, the auto-cruise switch, presets, speed, tracking,
//!    linkage and calibration), and the HomeBase arm of eufy's generic default-angle parsers sends SET_PAYLOAD
//!    6211 / 6212 instead. The user tests them.
//! Settings: `nightVision` → 1350 / 1277 `{channel, night_sion}` (or 1013 as an int pair when the camera reports 2002).
//! On/off (`enabled`, see [`power_wire`]): 1350 / 6250 `{switch: 0 on | 1 off}` (S4), or the direct binary 1035 frame
//! with value 0 on | 1 off (battery cameras). Each command waits for the station's result for (command id, channel).

use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

use crate::api::{Calibration, Error, Picture, PropValue, PtzOp, PtzPreset, PtzSettings};
use crate::backend::Core;
use crate::cloud::CloudParam;
use crate::json as j;
use crate::p2p::P2PSession;
use crate::wire::{self, cmd};

const PTZ_ROTATE: i32 = 6030;
const PTZ_ZOOM: i32 = 6203;
const PTZ_PRESET_QUERY: i32 = 6034;
const PTZ_PRESET_PREVIEW: i32 = 6035;
const PTZ_GO_ANYWHERE: i32 = 6475;
const PTZ_PRESET_PIC: i32 = 6097;
/// = "goto" on other cameras; on the S4 it STORES the slot. Only for an explicit SavePreset.
const PTZ_PRESET_SAVE: i32 = 6032;
const PTZ_PRESET_DELETE: i32 = 6033;
const PTZ_SET_DEFAULT_POSITION: i32 = 6242;
const PTZ_ROTATE_SPEED: i32 = 6015;
const PTZ_TRACKING: i32 = 6016;
const PTZ_LINKAGE: i32 = 6474;
const PTZ_CALIBRATE: i32 = 6251;
const PTZ_AUTO_CRUISE: i32 = 6031;
/// SPAN_CRUISE_PREVIEW: `{curise_type}` 9 = play the cruise route once, 10 = 360° look-around.
const PTZ_CRUISE_RUN: i32 = 6038;
const PTZ_DEFAULT_ANGLE: i32 = 6093;
const PTZ_DEFAULT_ANGLE_IDLE: i32 = 6094;
/// The idle times eufy's app offers for the default-angle return (seconds).
pub const IDLE_TIMES: [i32; 6] = [10, 20, 40, 60, 120, 300];
/// CMD_NOTIFY_PAYLOAD: the station's JSON notifies `{cmd, payload}`.
const NOTIFY_PAYLOAD: u16 = 1351;
const NIGHT_VISION_TYPE: i32 = 1277;
const IC_NIGHT_VISION_TYPE: u16 = 1013;
/// CMD_DEVS_SWITCH: a disable bit (0 = on) on these cameras.
const CAMERA_SWITCH: u16 = 1035;
/// COMMAND_APP_PRIVACY: `{switch}`, 1 = privacy = off.
const APP_PRIVACY: i32 = 6250;
const SET_DEVICE_NAME: u16 = 1217;
const STATION_CHANNEL: u8 = 255;

/// SDK `POWER_WIRE`: the param a camera's on/off is written to, per model, `standalone/HomeBase` ("-" = none).
fn power_wire_table(model: &str) -> &'static str {
    const GROUPS: &[(&str, &str)] = &[
        ("1035/6250", "T6310 T8352 T8354 T8400 T8401 T8410 T8411 T8416 T8417 T8419 T8441 T8442 T85M0 T85V0 T8W11 T8W11C"),
        ("6250", "T8162 T8172 T817L"),
        ("6250/1035", "T8110 T8110E T814X"),
        ("6090/6250", "T8410C T8414"),
        ("1035/-", "T8452 T8453"),
        ("-/1035", "T81A0"),
        ("-", "T7401 T84A1 T8790"),
    ];
    GROUPS.iter().find(|(_, ms)| ms.split(' ').any(|m| m == model)).map(|(w, _)| *w).unwrap_or("1035")
}

/// The param that switches this camera on/off on its HomeBase (6250 or 1035), or None when the control isn't offered.
pub(crate) fn power_wire(model: &str, attached: bool, device_type: Option<i32>) -> Option<i32> {
    if !attached || device_type == Some(104) { return None; }
    let m = model.trim().to_uppercase();
    match power_wire_table(&m).split('/').next_back()? {
        "6250" => Some(APP_PRIVACY),
        "1035" => if m.starts_with("T84") { None } else { Some(CAMERA_SWITCH as i32) },
        _ => None,
    }
}

pub(crate) fn as_on(v: &PropValue) -> Result<bool, Error> {
    match v {
        PropValue::Bool(b) => Ok(*b),
        PropValue::Int(n) => Ok(*n != 0),
        PropValue::Float(f) => Ok(*f as i64 != 0),
        PropValue::Str(s) if s == "true" => Ok(true),
        PropValue::Str(s) if s == "false" => Ok(false),
        _ => Err(Error::Other("enabled takes true or false".into())),
    }
}

/// Send, then wait for the result code of (command id, channel); one retry on codes 1–20 (SDK `WRITE_ANSWER`).
async fn answered(s: &Arc<P2PSession>, command_id: u16, channel: u8, timeout: Duration, send: impl Fn() -> bool) -> Result<(), Error> {
    for attempt in 0..2 {
        let log = s.log.clone();
        let (_g, rx) = s.listen_once(move |f| {
            if f.command_id == command_id && f.channel == channel {
                let code = P2PSession::result_code(f);
                log(&format!("[control] {command_id} ch{channel} answered: {} B, sign {}, code {}", f.data.len(), f.sign_code, code.map(|c| c.to_string()).unwrap_or_else(|| "unread".into())));
                code
            } else { None }
        });
        if !send() { return Err(Error::Other(format!("command {command_id} not sent (session not ready)"))); }
        let code = match tokio::time::timeout(timeout, rx).await { Ok(Ok(c)) => c, _ => return Err(Error::Timeout(format!("no answer to command {command_id}"))) };
        if code == 0 { return Ok(()); }
        if attempt == 0 && (1..=20).contains(&code) { continue; }
        return Err(Error::Other(format!("command {command_id} refused: {code}")));
    }
    Ok(())
}

async fn ready_session(core: &Arc<Core>, sn: &str) -> Result<Arc<P2PSession>, Error> {
    let s = core.control_session(sn).await?;
    if !s.has_level2_key() && !s.await_level2(Duration::from_secs(8)).await { return Err(Error::Other("the HomeBase session isn't ready (no level-2 key)".into())); }
    Ok(s)
}

/// Switch a HomeBase camera on or off and wait for the station's result (0 = done). Level-2 only.
pub(crate) async fn set_power(core: &Arc<Core>, sn: &str, on: bool) -> Result<(), Error> {
    let info = core.info(sn).await?;
    let wire_id = power_wire(info.model(), info.attached(), j::i(info.raw.get("device_type")))
        .ok_or_else(|| Error::Other(format!("{} can't be switched on/off from here", info.device.name)))?;
    let ch = core.camera_channel(sn).await?;
    let s = ready_session(core, sn).await?;
    let off = if on { 0 } else { 1 };
    if wire_id == APP_PRIVACY {
        // SDK powerCommand → setPayload(6250, {switch}, mValue3 0, camera channel), answered under 1350.
        answered(&s, cmd::SET_PAYLOAD, ch, Duration::from_secs(15), || s.send_control_level2(APP_PRIVACY, ch, j::json!({"switch": off}), 0)).await
    } else {
        // SDK sendDirectBinary: `[channel][value][account_id]` at signCode 8, outer command 1035, answered under 1035.
        let body = wire::direct_binary_body(off, &s.admin_user_id, Some(ch as i32)).ok_or_else(|| Error::Other("no account id".into()))?;
        answered(&s, CAMERA_SWITCH, ch, Duration::from_secs(15), || s.send_raw_level2(&body, ch, CAMERA_SWITCH, 8, 0)).await
    }
}

/// Rename a camera: SDK `SET_DEVICE_NAME` (1217), the 261-byte body at signCode 8 on the station channel (255); the
/// HomeBase passes the name on to the cloud. Only ever on the user's explicit rename.
pub(crate) async fn rename(core: &Arc<Core>, sn: &str, name: &str) -> Result<(), Error> {
    let clean = name.trim();
    if clean.is_empty() { return Err(Error::Other("the name can't be empty".into())); }
    let ch = core.camera_channel(sn).await?;
    let s = ready_session(core, sn).await?;
    let body = wire::device_name_body(ch as i32, clean, &s.admin_user_id).ok_or_else(|| Error::Other("no account id".into()))?;
    answered(&s, SET_DEVICE_NAME, STATION_CHANNEL, Duration::from_secs(15), || s.send_raw_level2(&body, STATION_CHANNEL, SET_DEVICE_NAME, 8, 0)).await
}

async fn control1700(core: &Arc<Core>, sn: &str, command_type: i32, data: Value) -> Result<(), Error> {
    let ch = core.camera_channel(sn).await?;
    let s = core.control_session(sn).await?;
    let json = j::json!({"commandType": command_type, "data": data}).to_string();
    answered(&s, cmd::CONTROL_PAYLOAD, ch, Duration::from_secs(10), || {
        if s.has_level2_key() { s.send_raw_level2(json.as_bytes(), ch, cmd::CONTROL_PAYLOAD, 8, 0) } else { s.send_string_command(cmd::CONTROL_PAYLOAD, &json, ch) }
    }).await
}

async fn set_payload(core: &Arc<Core>, sn: &str, command: i32, payload: Value, m_value3: i32, channel: Option<u8>) -> Result<(), Error> {
    let ch = match channel { Some(c) => c, None => core.camera_channel(sn).await? };
    let s = core.control_session(sn).await?;
    if !s.has_level2_key() {
        s.send_set_payload_level1(command, payload, ch);
        return Ok(());
    }
    answered(&s, cmd::SET_PAYLOAD, ch, Duration::from_secs(10), || s.send_control_level2(command, ch, payload.clone(), m_value3)).await
}

/// A 1700 query answered by a notify `{cmd: commandType, payload}` (read-only).
async fn control_query(core: &Arc<Core>, sn: &str, command_type: i32, data: Value) -> Result<Value, Error> {
    let ch = core.camera_channel(sn).await?;
    let s = core.control_session(sn).await?;
    let (_g, rx) = s.listen_once(move |f| {
        if j::i(f.j("cmd")) == Some(command_type) { f.j("payload").filter(|p| p.is_object()).cloned() } else { None }
    });
    s.send_control(command_type, data, ch);
    match tokio::time::timeout(Duration::from_secs(8), rx).await { Ok(Ok(v)) => Ok(v), _ => Err(Error::Timeout(format!("no answer to query {command_type}"))) }
}

/// A 6034 point → a preset: id = `index` | `id` | `value`; flags int or bool; zoom 1–8 (1 when absent).
pub(crate) fn parse_preset(p: &Value) -> Option<PtzPreset> {
    let flag = |k: &str| j::i(p.get(k)).unwrap_or(if j::b(p.get(k)) == Some(true) { 1 } else { 0 }) != 0;
    let id = j::i(p.get("index").or(p.get("id")).or(p.get("value")))?;
    Some(PtzPreset { id, enabled: flag("enable"), is_default: flag("isdefault"), zoom: j::i(p.get("zoom")).unwrap_or(1).clamp(1, 8) })
}

/// The camera's PTZ settings from its params; None for what it doesn't report.
pub(crate) fn ptz_settings_of(params: &std::collections::BTreeMap<i32, String>) -> PtzSettings {
    let num = |id: i32| params.get(&id).and_then(|v| {
        let t = v.trim().trim_matches('"');
        t.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f as i64).or(match t { "true" => Some(1), "false" => Some(0), _ => None })
    });
    PtzSettings {
        speed: num(PTZ_ROTATE_SPEED).map(|v| v as i32).filter(|v| (1..=5).contains(v)),
        tracking: num(PTZ_TRACKING).map(|v| v != 0),
        linkage: num(PTZ_LINKAGE).map(|v| v != 0),
        auto_cruise: num(PTZ_AUTO_CRUISE).map(|v| v != 0),
        default_angle: num(PTZ_DEFAULT_ANGLE).map(|v| v != 0),
        idle_seconds: num(PTZ_DEFAULT_ANGLE_IDLE).map(|v| v as i32).filter(|v| *v > 0),
    }
}

/// The camera's saved presets, parsed (read-only query).
pub(crate) async fn preset_list(core: &Arc<Core>, sn: &str) -> Result<Vec<PtzPreset>, Error> {
    Ok(presets(core, sn).await?.iter().filter_map(parse_preset).collect())
}

/// A preset's picture (read-only): 1700 / 6097 `{value}` answered by a notify `{data: base64 JPEG, index}`.
pub(crate) async fn preset_picture(core: &Arc<Core>, sn: &str, id: i32) -> Result<Option<Picture>, Error> {
    if !(0..=15).contains(&id) { return Err(Error::Other("preset must be 0–15".into())); }
    let ch = core.camera_channel(sn).await?;
    let s = core.control_session(sn).await?;
    let (_g, rx) = s.listen_once(move |f| {
        if j::i(f.j("cmd")) != Some(PTZ_PRESET_PIC) { return None; }
        let p = f.j("payload").filter(|p| p.is_object())?;
        // An answer for another slot (a picture asked just before) isn't this one's.
        if let Some(ix) = j::i(p.get("index")) { if ix != id { return None; } }
        Some(p.clone())
    });
    s.send_control(PTZ_PRESET_PIC, j::json!({"value": id}), ch);
    let p = match tokio::time::timeout(Duration::from_secs(8), rx).await { Ok(Ok(v)) => v, _ => return Err(Error::Timeout(format!("no picture for preset {}", id + 1))) };
    let Some(data) = j::sr(p.get("data")).filter(|d| !d.is_empty()) else { return Ok(None) };
    Ok(crate::bytes::base64_lenient(data).filter(|b| !b.is_empty()).map(|jpeg| Picture { jpeg, taken_at: None }))
}

/// Calibrate the pan/tilt motors: 1350 / 6251 `{res:0}`; the camera sweeps (up to a minute) and reports on a notify
/// for 6251, `error_info` -503 being eufy's "done" (server.mjs `ptzCalibrate`). Only on the user's confirmed request.
pub(crate) async fn calibrate(core: &Arc<Core>, sn: &str) -> Result<Calibration, Error> {
    let dev = core.info(sn).await?.device;
    if !dev.has_ptz() { return Err(Error::Other(format!("{} has no pan/tilt", dev.name))); }
    if !dev.dual_lens() { return Err(Error::Other(format!("calibration is only offered on the eufyCam S4, not on {}", dev.name))); }
    let ch = core.camera_channel(sn).await?;
    let s = ready_session(core, sn).await?;
    let t0 = std::time::Instant::now();
    let (_g, rx) = s.listen_once(move |f| {
        if f.command_id == NOTIFY_PAYLOAD && f.channel == ch && j::i(f.j("cmd")) == Some(PTZ_CALIBRATE) { f.j("payload").filter(|p| p.is_object()).cloned() } else { None }
    });
    if !s.send_control_level2(PTZ_CALIBRATE, ch, j::json!({"res": 0}), 0) { return Err(Error::Other("not connected to the HomeBase".into())); }
    let p = match tokio::time::timeout(Duration::from_secs(70), rx).await { Ok(Ok(v)) => v, _ => return Err(Error::Timeout("no answer to the calibration".into())) };
    let code = j::l(p.get("error_info"));
    Ok(Calibration { done: code == Some(-503), code, ms: t0.elapsed().as_millis() as u64 })
}

/// The camera's saved PTZ presets (read-only query).
pub(crate) async fn presets(core: &Arc<Core>, sn: &str) -> Result<Vec<Value>, Error> {
    Ok(j::arr(control_query(core, sn, PTZ_PRESET_QUERY, j::json!({"value": 0})).await?.get("points")).cloned().unwrap_or_default())
}

/// Move to preset `preset` (None: the home one) at the zoom it was saved with; returns that zoom (1–8). The preview
/// (6035) only turns the lens and the zoom stays where it was, so a preset saved at 1× still showed 3× after zooming
/// in. The zoom goes first and only when it differs from `current` (the zoom the camera last reported): a zoom
/// command sent while the lens is turning stops the turn. Never 6032 "goto" (overwrites the slot on the S4).
pub(crate) async fn go_to_preset(core: &Arc<Core>, sn: &str, preset: Option<i32>, current: Option<i32>) -> Result<i32, Error> {
    let dev = core.info(sn).await?.device;
    if !dev.has_ptz() { return Err(Error::Other(format!("{} has no pan/tilt", dev.name))); }
    if let Some(p) = preset {
        if !(0..=15).contains(&p) { return Err(Error::Other("preset must be 0–15".into())); }
    }
    let points = presets(core, sn).await?;
    let flag = |p: &Value, k: &str| j::i(p.get(k)).unwrap_or(if j::b(p.get(k)) == Some(true) { 1 } else { 0 }) != 0;
    let id_of = |p: &Value| j::i(p.get("index").or(p.get("id")).or(p.get("value"))).map(|v| v as i32);
    let enabled: Vec<&Value> = points.iter().filter(|p| flag(p, "enable")).collect();
    let point = match preset {
        None => enabled.iter().find(|p| flag(p, "isdefault")).or(enabled.first()).copied(),
        Some(want) => points.iter().find(|p| id_of(p) == Some(want)),
    };
    let id = preset.or_else(|| point.and_then(id_of)).ok_or_else(|| Error::Other("no home preset saved".into()))?;
    let zoom = (point.and_then(|p| j::i(p.get("zoom"))).unwrap_or(1) as i32).clamp(1, 8);
    if current != Some(zoom) {
        set_payload(core, sn, PTZ_ZOOM, j::json!({"x": 0, "y": 0, "w": 0, "h": 0, "offset": false, "orgZoom": 0, "dstZoom": zoom}), 0, None).await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    control1700(core, sn, PTZ_PRESET_PREVIEW, j::json!({"value": id})).await?;
    Ok(zoom)
}

/// The pan/tilt operations built from eufy's S4 plugin and measured on the S4 alone: refused for other cameras rather
/// than sent to firmware that may read the same ids differently.
fn s4_only(op: &PtzOp) -> bool {
    matches!(op, PtzOp::Aim(..) | PtzOp::Tracking(_) | PtzOp::Linkage(_) | PtzOp::AutoCruise(_) | PtzOp::CruiseOnce
        | PtzOp::LookAround | PtzOp::DefaultAngle(_) | PtzOp::DefaultAngleIdle(_))
}

pub(crate) async fn ptz(core: &Arc<Core>, sn: &str, op: PtzOp) -> Result<(), Error> {
    let dev = core.info(sn).await?.device;
    if !dev.has_ptz() { return Err(Error::Other(format!("{} has no pan/tilt", dev.name))); }
    if s4_only(&op) && !dev.dual_lens() { return Err(Error::Other(format!("that is only offered on the eufyCam S4, not on {}", dev.name))); }
    match op {
        PtzOp::Move(dir) => {
            let rotate = match dir.as_str() { "left" => 1, "right" => 2, "up" => 3, "down" => 4, _ => return Err(Error::Other("direction must be left/right/up/down".into())) };
            control1700(core, sn, PTZ_ROTATE, j::json!({"cmd_type": 1, "rotate_type": rotate, "zoom": 1})).await
        }
        PtzOp::Zoom(level) => {
            if !(1..=16).contains(&level) { return Err(Error::Other("zoom must be 1–16".into())); }
            set_payload(core, sn, PTZ_ZOOM, j::json!({"x": 0, "y": 0, "w": 0, "h": 0, "offset": false, "orgZoom": 0, "dstZoom": level}), 0, None).await
        }
        PtzOp::Preview(preset) => go_to_preset(core, sn, Some(preset), None).await.map(|_| ()),
        PtzOp::Home => go_to_preset(core, sn, None, None).await.map(|_| ()),
        PtzOp::SavePreset(preset) => {
            // As the eufy app saves one (SDK `presetSave`): the slot's thumbnail first, then the save frame.
            if !(0..=15).contains(&preset) { return Err(Error::Other("preset must be 0–15".into())); }
            control1700(core, sn, PTZ_PRESET_PIC, j::json!({"value": preset})).await?;
            control1700(core, sn, PTZ_PRESET_SAVE, j::json!({"settingstate": 0, "value": preset})).await
        }
        PtzOp::DeletePreset(preset) => {
            if !(0..=15).contains(&preset) { return Err(Error::Other("preset must be 0–15".into())); }
            control1700(core, sn, PTZ_PRESET_DELETE, j::json!({"value": preset})).await
        }
        PtzOp::SetHomePreset(preset) => {
            if !(0..=15).contains(&preset) { return Err(Error::Other("preset must be 0–15".into())); }
            set_payload(core, sn, PTZ_SET_DEFAULT_POSITION, j::json!({"index": preset, "settingstate": 0}), 0, None).await
        }
        PtzOp::TurnSpeed(v) => {
            if !(1..=5).contains(&v) { return Err(Error::Other("speed must be 1–5".into())); }
            control1700(core, sn, PTZ_ROTATE_SPEED, j::json!({"value": v})).await
        }
        PtzOp::Tracking(on) => control1700(core, sn, PTZ_TRACKING, j::json!({"value": on as i32})).await,
        PtzOp::Linkage(on) => set_payload(core, sn, PTZ_LINKAGE, j::json!({"enable": on as i32}), 0, None).await,
        PtzOp::AutoCruise(on) => control1700(core, sn, PTZ_AUTO_CRUISE, j::json!({"value": on as i32})).await,
        PtzOp::CruiseOnce => control1700(core, sn, PTZ_CRUISE_RUN, j::json!({"curise_type": 9})).await,
        PtzOp::LookAround => control1700(core, sn, PTZ_CRUISE_RUN, j::json!({"curise_type": 10})).await,
        PtzOp::DefaultAngle(on) => control1700(core, sn, PTZ_DEFAULT_ANGLE, j::json!({"value": on as i32})).await,
        PtzOp::DefaultAngleIdle(secs) => {
            if !IDLE_TIMES.contains(&secs) { return Err(Error::Other("idle time must be 10, 20, 40, 60, 120 or 300 s".into())); }
            control1700(core, sn, PTZ_DEFAULT_ANGLE_IDLE, j::json!({"value": secs})).await
        }
        PtzOp::Aim(x, y) => {
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) { return Err(Error::Other("x and y must be 0..1".into())); }
            let (x, y) = correct_aim(x, y);
            let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
            set_payload(core, sn, PTZ_GO_ANYWHERE, j::json!({"func": 1, "id": 0, "x": r3(x), "y": r3(y), "w": 0, "h": 0, "camera_id": 0}), 0, None).await
        }
    }
}

// Measured on this S4 (server.mjs): landing error of an aimed point at 1×, by the target's height in the wide view.
const AIM_ERR_X: f64 = 0.04;
const AIM_ERR_Y: [(f64, f64); 3] = [(0.3, -0.21), (0.55, -0.096), (0.8, -0.067)];

pub(crate) fn correct_aim(x: f64, y: f64) -> (f64, f64) {
    let t = AIM_ERR_Y;
    let ey = if y <= t[0].0 { t[0].1 } else if y >= t[2].0 { t[2].1 } else {
        let i = t.iter().position(|p| p.0 >= y).unwrap();
        let ((y0, e0), (y1, e1)) = (t[i - 1], t[i]);
        e0 + (y - y0) / (y1 - y0) * (e1 - e0)
    };
    ((x + AIM_ERR_X).clamp(0.0, 1.0), (y + ey).clamp(0.0, 1.0))
}

fn night_vision_mode(v: &PropValue) -> Result<i64, Error> {
    match v {
        PropValue::Int(n) => Ok(*n),
        PropValue::Float(f) => Ok(*f as i64),
        PropValue::Str(s) => s.parse::<i64>().ok().or(match s.to_lowercase().as_str() {
            "off" => Some(0), "infrared" => Some(1), "full color" | "fullcolor" | "spotlight" | "color" => Some(2), _ => None,
        }).ok_or_else(|| Error::Other(format!("unknown night vision mode {s}"))),
        _ => Err(Error::Other("nightVision takes 0 (off), 1 (infrared) or 2 (full colour)".into())),
    }
}

/// What the eufy app stores in the cloud after this write (its plugins' `update: {needUpdate, cmd, paramValue}`), or
/// None when it stores nothing we know of: nightVision by 1277 → `{1277, mode as text}`. The older night vision write
/// (1013, cameras reporting 2002) isn't answered by the station, so nothing is stored. On/off isn't uploaded for now
/// (the HomeBase reports it itself, and the plugins disagree), as in the Kotlin core.
pub(crate) fn cloud_param(name: &str, value: &PropValue, params: &std::collections::BTreeMap<i32, String>) -> Option<CloudParam> {
    match name {
        "nightVision" => {
            if params.contains_key(&2002) && !params.contains_key(&NIGHT_VISION_TYPE) { return None; }
            Some(CloudParam { ty: NIGHT_VISION_TYPE, value: night_vision_mode(value).ok()?.to_string() })
        }
        _ => None,
    }
}

/// Change a setting on the station and wait for its confirmation. Never run by tests.
pub(crate) async fn set_property(core: &Arc<Core>, sn: &str, name: &str, value: &PropValue) -> Result<(), Error> {
    let info = core.info(sn).await?;
    match name {
        "nightVision" => {
            let nv = night_vision_mode(value)?;
            let on2002 = info.params.contains_key(&2002) && !info.params.contains_key(&NIGHT_VISION_TYPE);
            if on2002 {
                if !(0..=3).contains(&nv) { return Err(Error::Other("nightVision must be 0–3".into())); }
                let ch = core.camera_channel(sn).await?;
                let s = core.control_session(sn).await?;
                s.send_int_string(IC_NIGHT_VISION_TYPE, nv as i32, ch as i32, "", ch, 1); // SDK: int-pair form, no answer awaited
            } else {
                if !(0..=2).contains(&nv) { return Err(Error::Other("nightVision must be 0 (off), 1 (infrared) or 2 (full colour)".into())); }
                // SDK: envelope on channel 0, the camera's channel inside the payload.
                let ch = core.camera_channel(sn).await?;
                set_payload(core, sn, NIGHT_VISION_TYPE, j::json!({"channel": ch, "night_sion": nv}), 0, Some(0)).await?;
            }
            Ok(())
        }
        "enabled" => set_power(core, sn, as_on(value)?).await,
        _ => Err(Error::Other(format!("setting {name} is not supported (supported: nightVision, enabled)"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s4_only_ptz_operations() {
        for op in [PtzOp::Aim(0.5, 0.5), PtzOp::Tracking(true), PtzOp::Linkage(false), PtzOp::AutoCruise(true), PtzOp::CruiseOnce, PtzOp::LookAround, PtzOp::DefaultAngle(true), PtzOp::DefaultAngleIdle(60)] {
            assert!(s4_only(&op), "{op:?}");
        }
        for op in [PtzOp::Move("left".into()), PtzOp::Zoom(2), PtzOp::Home, PtzOp::Preview(1), PtzOp::SavePreset(1), PtzOp::DeletePreset(1), PtzOp::SetHomePreset(1), PtzOp::TurnSpeed(3)] {
            assert!(!s4_only(&op), "{op:?}");
        }
    }

    #[test]
    fn power_wires() {
        assert_eq!(power_wire("T8172", true, None), Some(APP_PRIVACY));
        assert_eq!(power_wire("T8160", true, None), Some(CAMERA_SWITCH as i32));
        assert_eq!(power_wire("T8160", false, None), None);
        assert_eq!(power_wire("T8410", true, None), Some(APP_PRIVACY));
        assert_eq!(power_wire("T8452", true, None), None);
        assert_eq!(power_wire("T8441", true, None), Some(APP_PRIVACY));
    }

    #[test]
    fn cloud_param_of_a_write() {
        let mut s4 = std::collections::BTreeMap::new();
        s4.insert(1277, "1".to_string());
        s4.insert(6250, "0".to_string());
        assert_eq!(cloud_param("nightVision", &PropValue::Int(2), &s4), Some(CloudParam { ty: 1277, value: "2".into() }));
        assert_eq!(cloud_param("nightVision", &PropValue::Str("infrared".into()), &s4), Some(CloudParam { ty: 1277, value: "1".into() }));
        assert_eq!(cloud_param("nightVision", &PropValue::Str("0".into()), &s4), Some(CloudParam { ty: 1277, value: "0".into() }));
        let mut old = std::collections::BTreeMap::new();
        old.insert(2002, "1".to_string());
        assert_eq!(cloud_param("nightVision", &PropValue::Int(1), &old), None);
        assert_eq!(cloud_param("enabled", &PropValue::Bool(false), &s4), None);
        assert_eq!(cloud_param("rotationSpeed", &PropValue::Int(2), &s4), None);
    }

    #[test]
    fn preset_points() {
        let p = parse_preset(&j::json!({"index": 2, "enable": 1, "isdefault": true, "zoom": 12})).unwrap();
        assert_eq!(p, PtzPreset { id: 2, enabled: true, is_default: true, zoom: 8 });
        let p = parse_preset(&j::json!({"id": "3", "enable": false})).unwrap();
        assert_eq!(p, PtzPreset { id: 3, enabled: false, is_default: false, zoom: 1 });
        assert_eq!(parse_preset(&j::json!({"value": 0, "enable": true, "zoom": 0})).unwrap().zoom, 1);
        assert!(parse_preset(&j::json!({"enable": 1})).is_none());
    }

    #[test]
    fn ptz_settings_from_params() {
        let mut p = std::collections::BTreeMap::new();
        assert_eq!(ptz_settings_of(&p), PtzSettings::default());
        p.insert(6015, "3".to_string());
        p.insert(6016, "0".to_string());
        p.insert(6474, "1".to_string());
        p.insert(6031, "\"1\"".to_string());
        p.insert(6093, "true".to_string());
        p.insert(6094, "120".to_string());
        assert_eq!(ptz_settings_of(&p), PtzSettings { speed: Some(3), tracking: Some(false), linkage: Some(true), auto_cruise: Some(true), default_angle: Some(true), idle_seconds: Some(120) });
        p.insert(6015, "9".to_string());
        p.insert(6094, "junk".to_string());
        let s = ptz_settings_of(&p);
        assert_eq!((s.speed, s.idle_seconds), (None, None));
    }

    #[test]
    fn aim_correction() {
        let (x, y) = correct_aim(0.5, 0.55);
        assert!((x - 0.54).abs() < 1e-9 && (y - 0.454).abs() < 1e-9);
        assert_eq!(correct_aim(1.0, 0.0), (1.0, 0.0));
    }
}
