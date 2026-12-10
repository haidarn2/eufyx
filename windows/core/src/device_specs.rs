//! Which camera settings each model offers and how each one is written (Kotlin `DeviceSpecs.kt`): pure tables,
//! unit-tested below. Read from eufy's plugin scripts (reference/eufy-plugins: T8172 = S4, T8160 = eufyCam 3, T8600 =
//! Garage) for a camera attached to a HomeBase 3 (the plugins' non-"SINGLE" branch). The plugin's action output
//! `{cmd, subCmd?, params, update: {cmd, paramValue}}` maps to our wire like this:
//!  - `cmd: SET_PAYLOAD (1350), subCmd: X` → [`Wire::Payload`] (the 1350 envelope, inner cmd X, mValue3 0);
//!  - `cmd: DOOR_BELL_PAYLOAD (1700), subCmd: X` → [`Wire::Control`] (`{commandType: X, data: params}`);
//!  - `cmd: X` with one int value (`{value | enable | duration | interval | ledStatus, channel?}`) → [`Wire::Direct`],
//!    the level-2 int-string body `[channel][value][account_id]` under outer command X (how the SDK sends 1035 and how
//!    eufy-security-client sends 1011/1045/1210/1249/1250/1251 for HomeBase cameras);
//!  - `cmd: 1271` (snooze) → [`Wire::Json`], the bare JSON `{account_id, …}` under outer command 1271 (SDK, from a
//!    capture of the app's frame).
//!
//! The cloud upload is the plugin's `update` (plus `extUpdates`): `{param_type, param_value as text}`.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use crate::api::Error;
use crate::bytes::{b64, base64_lenient};
use crate::cloud::CloudParam;
use crate::json as j;

// ---- public types (re-exported by the crate) ----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind { Switch, Choice, Flags }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingOption { pub value: i64, pub label: &'static str }

/// One setting on a camera's page that can be changed there. `value`: 0/1 for a switch, the option's value for a
/// choice, a bitmask for flags (only the `options` bits are shown and changed).
#[derive(Clone, Debug, PartialEq)]
pub struct CameraSetting {
    pub key: &'static str,
    /// "Detection" | "Recording" | "Video" | "Indicators" | "Notifications".
    pub group: &'static str,
    pub label: &'static str,
    pub kind: SettingKind,
    pub value: Option<i64>,
    pub options: &'static [SettingOption],
    pub help: Option<&'static str>,
}

impl CameraSetting {
    pub fn has(&self, bit: i64) -> bool { self.value.map(|v| v & bit == bit).unwrap_or(false) }
}

/// A camera's notifications are snoozed for `minutes` from `start_sec` (epoch seconds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snooze { pub start_sec: i64, pub minutes: i64 }

impl Snooze {
    pub fn until_sec(&self) -> i64 { self.start_sec + self.minutes * 60 }
}

/// What the camera page can show and change for one camera.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraSettings {
    pub settings: Vec<CameraSetting>,
    /// The active snooze, or None (none, or it has run out).
    pub snooze: Option<Snooze>,
    pub can_snooze: bool,
    /// Whether the Wi-Fi signal test is offered (the S4).
    pub signal_test: bool,
    /// Where the values came from: true = the HomeBase's param table, false = eufy's cloud copy.
    pub from_station: bool,
}

// ---- plans ------------------------------------------------------------------------------------------------------

/// One P2P frame of a write.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Wire {
    /// 1350 envelope `{account_id, cmd, mChannel: channel, mValue3, payload}`, answered under 1350 on `channel`.
    Payload { cmd: i32, payload: Value, channel: i32, m_value3: i32 },
    /// 1700 `{commandType, data}` on `channel`, answered under 1700.
    Control { command_type: i32, data: Value, channel: i32 },
    /// `[channel][value][account_id]` under outer command `cmd` on `channel` (signCode 8), answered under `cmd`.
    Direct { cmd: u16, value: i32, channel: i32 },
    /// Bare JSON `{account_id, …fields}` under outer command `cmd` on `channel`; `account_key` names the account field
    /// (1204's is `account`).
    Json { cmd: u16, fields: Value, channel: i32, account_key: &'static str },
}

/// Tells from a fresh station table (the camera's channel) whether a write took.
pub(crate) type Check = Arc<dyn Fn(&BTreeMap<i32, String>) -> bool + Send + Sync>;

/// What a write sends, uploads to the cloud afterwards, and changes in the held station table. `check` tells from a
/// fresh table whether the write took, where the station keeps the value in another form than the one sent (zones);
/// else the `table` values are compared as text.
#[derive(Clone)]
pub(crate) struct Plan { pub wires: Vec<Wire>, pub cloud: Vec<CloudParam>, pub table: Vec<(i32, String)>, pub check: Option<Check> }

/// What a write needs to know besides the value; `params`: the camera's current ones (a write that rewrites a stored
/// JSON, the S4's 2730, keeps the rest of it); `account`: the admin user id, for a body that carries it.
pub(crate) struct Ctx { pub model: String, pub channel: i32, pub now_sec: i64, pub params: BTreeMap<i32, String>, pub account: Option<String> }

type Read = fn(&BTreeMap<i32, String>) -> Option<i64>;
type Build = fn(&Ctx, i64) -> Plan;

pub(crate) struct Spec {
    key: &'static str,
    group: &'static str,
    label: &'static str,
    kind: SettingKind,
    options: &'static [SettingOption],
    help: Option<&'static str>,
    read: Read,
    plan: Build,
}

impl Spec {
    fn setting(&self, p: &BTreeMap<i32, String>) -> CameraSetting {
        CameraSetting { key: self.key, group: self.group, label: self.label, kind: self.kind, value: (self.read)(p), options: self.options, help: self.help }
    }
}

// ---- params -------------------------------------------------------------------------------------------------------

/// A param's value as a whole number ("1", "60", "true"), or None.
pub(crate) fn num(v: Option<&String>) -> Option<i64> {
    let t = v?.trim().trim_matches('"');
    t.parse::<i64>().ok().or_else(|| t.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f as i64)).or(match t.to_lowercase().as_str() { "true" => Some(1), "false" => Some(0), _ => None })
}

fn on_off(p: &BTreeMap<i32, String>, id: i32) -> Option<i64> { num(p.get(&id)).map(|v| (v != 0) as i64) }
/// Stored inverted (0 = on): 1251 end clip early, 1288 record_mute.
fn inverted(p: &BTreeMap<i32, String>, id: i32) -> Option<i64> { num(p.get(&id)).map(|v| (v == 0) as i64) }
fn cp(id: i32, v: impl ToString) -> CloudParam { CloudParam { ty: id, value: v.to_string() } }
fn one(w: Wire, cloud: Vec<CloudParam>, id: i32, v: i64) -> Plan { Plan { wires: vec![w], cloud, table: vec![(id, v.to_string())], check: None } }
const fn o(value: i64, label: &'static str) -> SettingOption { SettingOption { value, label } }

pub(crate) const MOTION_ENABLE: i32 = 6040; // INDOOR_MOTION_ENABLE (S4, Garage): 1700 {status}
pub(crate) const PIR_SWITCH: i32 = 1011; // battery cameras: direct {enable}
pub(crate) const PIR_SENSITIVITY: i32 = 1210; // APP_CMD_SET_PIRSENSITIVITY: direct {value: "1".."7", channel}
pub(crate) const SENSITIVITY_SOLO: i32 = 6070; // the S4's extra upload for 1210
pub(crate) const MOTION_SENSITIVITY: i32 = 1276; // Garage: 1350 {channel, sensitivity}
pub(crate) const AI_DETECT_TYPE: i32 = 1298;
pub(crate) const RECORD_DURATION: i32 = 1249;
pub(crate) const RECORD_INTERVAL: i32 = 1250;
pub(crate) const RECORD_AUTO_STOP: i32 = 1251;
pub(crate) const PRE_RECORD: i32 = 6257;
pub(crate) const AUDIO_RECORDING: i32 = 1288; // DOORBELL_AUDIO_RECORDING_SWITCH {record_mute, channel}, inverted
pub(crate) const CONTINUOUS: i32 = 6010;
pub(crate) const LED: i32 = 1045; // SET_LED_STATUS {ledStatus}
pub(crate) const NOTIFY_ALL: i32 = 6027; // INDOOR_NOTIFY_ALL
pub(crate) const SNOOZE: i32 = 1271;
pub(crate) const LIVE_QUALITY_S4: i32 = 2730; // APP_CMD_MULTICAM_SET_VIDEO_QUAILTY: 1350 {quality, mode: -1, primary_view: -1}
pub(crate) const LIVE_QUALITY_OTHER: i32 = 1705; // STREAMING_QUALITY_OTHER (T8160): direct {quality}
pub(crate) const SNAPSHOT: i32 = 6453; // APP_CMD_SET_SNAPSHOT ("Smart Snapshot"): 1350 {enable, interval (s)}

static SENSITIVITY: [SettingOption; 7] = [o(1, "1 (lowest)"), o(2, "2"), o(3, "3"), o(4, "4 (default)"), o(5, "5"), o(6, "6"), o(7, "7 (highest)")];
static CLIP_LENGTHS: [SettingOption; 8] = [o(10, "10 s"), o(20, "20 s"), o(30, "30 s"), o(45, "45 s"), o(60, "1 min"), o(90, "1.5 min"), o(120, "2 min"), o(180, "3 min")];
static RETRIGGER: [SettingOption; 8] = [o(0, "None"), o(5, "5 s"), o(10, "10 s"), o(15, "15 s"), o(20, "20 s"), o(30, "30 s"), o(45, "45 s"), o(60, "1 min")];
/// 1298 bits (plugin `{1:3, 2:4, 3:8, 4:32768}`): person = 1|2, vehicle 4, pet 8, all other motion 32768.
static DETECTION: [SettingOption; 4] = [o(3, "Person"), o(4, "Vehicle"), o(8, "Pet"), o(32768, "All other motion")];
/// 6027 bits (plugin NotificationAiSwitchParser6027): the S4's per-type notification switches.
static NOTIFY_TYPES_S4: [SettingOption; 6] = [o(2, "Person"), o(512, "Vehicle"), o(4, "Pet"), o(1, "Other motion"), o(16, "Sound"), o(65536, "Face")];
/// The plugin clears a bit with `a &= 524287 ^ bit`.
const NOTIFY_MASK: i64 = 524287;
/// The S4's live view resolutions: eufy's own thing description (`get_things_list`, `live_streaming_resolution`).
static LIVE_S4: [SettingOption; 5] = [o(0, "Auto"), o(4, "4K Ultra"), o(3, "2K HD"), o(2, "Full HD (1080p)"), o(1, "720p")];
/// Battery cameras (v16): 1705, eufy's values 5 Auto, 6 Low, 7 Medium, 8 High, 10 4K.
static LIVE_1705: [SettingOption; 5] = [o(5, "Auto"), o(10, "4K Ultra"), o(8, "High"), o(7, "Medium"), o(6, "Low")];
static SNAPSHOTS: [SettingOption; 5] = [o(0, "Off"), o(600, "Every 10 min"), o(900, "Every 15 min"), o(1800, "Every 30 min"), o(3600, "Every hour")];

/// A JSON param that may be base64 (the cloud's copy) or plain (the station table's).
fn json_param(v: Option<&String>) -> Option<serde_json::Map<String, Value>> {
    let t = v?.trim();
    if t.is_empty() { return None; }
    let text = if t.starts_with('{') { t.to_string() } else { String::from_utf8(base64_lenient(t)?).ok()?.replace('\0', "") };
    match j::parse(text.trim())? { Value::Object(o) => Some(o), _ => None }
}

/// The 6453 value as the snapshot setting: 0 when off, else the interval (s).
pub(crate) fn snapshot_of(v: Option<&String>) -> Option<i64> {
    let o = json_param(v)?;
    let on = j::l(o.get("enable"))?;
    Some(if on == 0 { 0 } else { j::l(o.get("interval")).unwrap_or(1800) })
}

/// 2730's active view mode: mode_0's when cur_mode is 0, 1, -1 or missing, else mode_1's (`_assignLive2730`).
fn active_mode_2730(o: &serde_json::Map<String, Value>) -> &'static str {
    match j::l(o.get("cur_mode")) { None | Some(0) | Some(1) | Some(-1) => "mode_0", _ => "mode_1" }
}

pub(crate) fn quality_2730(v: Option<&String>) -> Option<i64> {
    let o = json_param(v)?;
    j::l(o.get(active_mode_2730(&o))?.get("quality"))
}

/// The S4's 2730 write; the upload (and held value) is the stored JSON with only the active mode's quality changed.
fn live_s4_plan(c: &Ctx, v: i64) -> Plan {
    let wire = Wire::Payload { cmd: LIVE_QUALITY_S4, payload: j::json!({"quality": v, "mode": -1, "primary_view": -1}), channel: c.channel, m_value3: 0 };
    let Some(mut cur) = json_param(c.params.get(&LIVE_QUALITY_S4)) else { return Plan { wires: vec![wire], cloud: vec![], table: vec![], check: None } };
    let mode = active_mode_2730(&cur);
    let mut inner = match cur.get(mode) { Some(Value::Object(m)) => m.clone(), _ => serde_json::Map::new() };
    inner.insert("quality".into(), j::json!(v));
    cur.insert(mode.into(), Value::Object(inner));
    let text = Value::Object(cur).to_string();
    Plan { wires: vec![wire], cloud: vec![cp(LIVE_QUALITY_S4, b64(text.as_bytes()))], table: vec![(LIVE_QUALITY_S4, text)], check: None }
}

fn snapshot_plan(c: &Ctx, v: i64) -> Plan {
    let body = j::json!({"enable": (v > 0) as i64, "interval": if v > 0 { v } else { 1800 }});
    let text = body.to_string();
    Plan { wires: vec![Wire::Payload { cmd: SNAPSHOT, payload: body, channel: c.channel, m_value3: 0 }], cloud: vec![cp(SNAPSHOT, b64(text.as_bytes()))], table: vec![(SNAPSHOT, text)], check: None }
}

const MOTION_6040: Spec = Spec {
    key: "motionDetection", group: "Detection", label: "Motion detection", kind: SettingKind::Switch, options: &[], help: Some("Detect and record motion"),
    read: |p| on_off(p, MOTION_ENABLE),
    plan: |c, v| one(Wire::Control { command_type: MOTION_ENABLE, data: j::json!({"status": v}), channel: c.channel }, vec![cp(MOTION_ENABLE, v)], MOTION_ENABLE, v),
};
const MOTION_1011: Spec = Spec {
    key: "motionDetection", group: "Detection", label: "Motion detection", kind: SettingKind::Switch, options: &[], help: Some("Detect and record motion"),
    read: |p| on_off(p, PIR_SWITCH).or(on_off(p, MOTION_ENABLE)),
    plan: |c, v| one(Wire::Direct { cmd: PIR_SWITCH as u16, value: v as i32, channel: c.channel }, vec![cp(PIR_SWITCH, v)], PIR_SWITCH, v),
};
fn sensitivity_read(p: &BTreeMap<i32, String>, id: i32) -> Option<i64> { num(p.get(&id)).filter(|v| (1..=7).contains(v)) }
/// S4 (DetectionSensitivityV2Parser v2, not SINGLE): 1210 `{value: "N", channel}`, also uploading 6070.
const SENSITIVITY_S4: Spec = Spec {
    key: "sensitivity", group: "Detection", label: "Motion sensitivity", kind: SettingKind::Choice, options: &SENSITIVITY, help: None,
    read: |p| sensitivity_read(p, PIR_SENSITIVITY),
    plan: |c, v| one(Wire::Direct { cmd: PIR_SENSITIVITY as u16, value: v as i32, channel: c.channel }, vec![cp(PIR_SENSITIVITY, v), cp(SENSITIVITY_SOLO, v)], PIR_SENSITIVITY, v),
};
const SENSITIVITY_BATTERY: Spec = Spec {
    key: "sensitivity", group: "Detection", label: "Motion sensitivity", kind: SettingKind::Choice, options: &SENSITIVITY, help: None,
    read: |p| sensitivity_read(p, PIR_SENSITIVITY),
    plan: |c, v| one(Wire::Direct { cmd: PIR_SENSITIVITY as u16, value: v as i32, channel: c.channel }, vec![cp(PIR_SENSITIVITY, v)], PIR_SENSITIVITY, v),
};
/// Garage (inline in its base module): 1350/1276 `{channel, sensitivity}`.
const SENSITIVITY_GARAGE: Spec = Spec {
    key: "sensitivity", group: "Detection", label: "Motion sensitivity", kind: SettingKind::Choice, options: &SENSITIVITY, help: None,
    read: |p| sensitivity_read(p, MOTION_SENSITIVITY),
    plan: |c, v| one(Wire::Payload { cmd: MOTION_SENSITIVITY, payload: j::json!({"channel": c.channel, "sensitivity": v}), channel: c.channel, m_value3: 0 }, vec![cp(MOTION_SENSITIVITY, v)], MOTION_SENSITIVITY, v),
};
/// 1350/1298 `{ai_detect_type, channel}`, envelope on channel 0 (as for 1277); other bits are kept as they are.
const DETECTION_TYPES: Spec = Spec {
    key: "detectionTypes", group: "Detection", label: "Detect", kind: SettingKind::Flags, options: &DETECTION, help: Some("What starts a recording"),
    read: |p| num(p.get(&AI_DETECT_TYPE)).or_else(|| p.get(&AI_DETECT_TYPE).and_then(|v| j::parse(v)).and_then(|v| j::l(v.get("ai_detect_type")))),
    plan: |c, v| one(Wire::Payload { cmd: AI_DETECT_TYPE, payload: j::json!({"ai_detect_type": v, "channel": c.channel}), channel: 0, m_value3: 0 }, vec![cp(AI_DETECT_TYPE, v)], AI_DETECT_TYPE, v),
};
const CLIP_LENGTH: Spec = Spec {
    key: "clipLength", group: "Recording", label: "Clip length", kind: SettingKind::Choice, options: &CLIP_LENGTHS, help: Some("How long an event recording runs"),
    read: |p| num(p.get(&RECORD_DURATION)),
    plan: |c, v| one(Wire::Direct { cmd: RECORD_DURATION as u16, value: v as i32, channel: c.channel }, vec![cp(RECORD_DURATION, v)], RECORD_DURATION, v),
};
const RETRIGGER_SPEC: Spec = Spec {
    key: "retrigger", group: "Recording", label: "Retrigger interval", kind: SettingKind::Choice, options: &RETRIGGER, help: Some("Wait before the next recording (and notification)"),
    read: |p| num(p.get(&RECORD_INTERVAL)),
    plan: |c, v| one(Wire::Direct { cmd: RECORD_INTERVAL as u16, value: v as i32, channel: c.channel }, vec![cp(RECORD_INTERVAL, v)], RECORD_INTERVAL, v),
};
/// 1251 `{enable: !on}`: stored inverted (0 = end early).
const END_CLIP_EARLY: Spec = Spec {
    key: "endClipEarly", group: "Recording", label: "End clip early", kind: SettingKind::Switch, options: &[], help: Some("Stop recording when the motion stops"),
    read: |p| inverted(p, RECORD_AUTO_STOP),
    plan: |c, v| { let raw = 1 - v; one(Wire::Direct { cmd: RECORD_AUTO_STOP as u16, value: raw as i32, channel: c.channel }, vec![cp(RECORD_AUTO_STOP, raw)], RECORD_AUTO_STOP, raw) },
};
const PRE_RECORD_SPEC: Spec = Spec {
    key: "preRecord", group: "Recording", label: "Pre-recording", kind: SettingKind::Switch, options: &[], help: Some("Keep the seconds before the motion too"),
    read: |p| on_off(p, PRE_RECORD),
    plan: |c, v| one(Wire::Payload { cmd: PRE_RECORD, payload: j::json!({"value": v}), channel: c.channel, m_value3: 0 }, vec![cp(PRE_RECORD, v)], PRE_RECORD, v),
};
/// 1350/1288 `{record_mute: !on, channel}` (HomeBase branch of AudioRecordingOnOffParser v1).
const AUDIO_RECORDING_SPEC: Spec = Spec {
    key: "audioRecording", group: "Recording", label: "Record audio", kind: SettingKind::Switch, options: &[], help: Some("Sound in the recordings"),
    read: |p| inverted(p, AUDIO_RECORDING).or(on_off(p, 6012)),
    plan: |c, v| { let mute = 1 - v; one(Wire::Payload { cmd: AUDIO_RECORDING, payload: j::json!({"record_mute": mute, "channel": c.channel}), channel: c.channel, m_value3: 0 }, vec![cp(AUDIO_RECORDING, mute)], AUDIO_RECORDING, mute) },
};
/// 1700/6010 `{enable}`; on when 6010 is 1 or 2.
const CONTINUOUS_SPEC: Spec = Spec {
    key: "continuous", group: "Recording", label: "24/7 recording", kind: SettingKind::Switch, options: &[], help: Some("Record all the time to the HomeBase"),
    read: |p| num(p.get(&CONTINUOUS)).map(|v| (v == 1 || v == 2) as i64),
    plan: |c, v| one(Wire::Control { command_type: CONTINUOUS, data: j::json!({"enable": v}), channel: c.channel }, vec![cp(CONTINUOUS, v)], CONTINUOUS, v),
};
/// "Smart Snapshot" (CameraSnapshotSettingParser): a still every N seconds, stored on the HomeBase. 6453 is JSON
/// (base64 in the cloud) `{enable, interval}`; eufy's default is `{enable: 0, interval: 1800}`.
const SNAPSHOT_SPEC: Spec = Spec {
    key: "snapshot", group: "Recording", label: "Timed snapshots", kind: SettingKind::Choice, options: &SNAPSHOTS, help: Some("A still picture on the HomeBase every so often"),
    read: |p| snapshot_of(p.get(&SNAPSHOT)),
    plan: snapshot_plan,
};
/// Live view resolution, S4 (LiveStreamingResolutionParser v6): 2730 holds base64 JSON
/// `{mode_0: {quality}, mode_1: {quality}, cur_mode}`; the write changes only the active mode's quality.
const LIVE_RESOLUTION_S4: Spec = Spec {
    key: "liveResolution", group: "Video", label: "Live view resolution", kind: SettingKind::Choice, options: &LIVE_S4, help: None,
    read: |p| quality_2730(p.get(&LIVE_QUALITY_S4)),
    plan: live_s4_plan,
};
/// Live view resolution, battery cameras: direct 1705; 0–3 are the same steps without high compression (the plugin
/// shows them as Auto), read as their match.
const LIVE_RESOLUTION_1705: Spec = Spec {
    key: "liveResolution", group: "Video", label: "Live view resolution", kind: SettingKind::Choice, options: &LIVE_1705, help: None,
    read: |p| num(p.get(&LIVE_QUALITY_OTHER)).map(|v| if (0..=3).contains(&v) { v + 5 } else { v }),
    plan: |c, v| one(Wire::Direct { cmd: LIVE_QUALITY_OTHER as u16, value: v as i32, channel: c.channel }, vec![cp(LIVE_QUALITY_OTHER, v)], LIVE_QUALITY_OTHER, v),
};
/// HomeBase branch of LedOnOffParser: 1045 `{ledStatus}`.
const STATUS_LED: Spec = Spec {
    key: "statusLed", group: "Indicators", label: "Status light", kind: SettingKind::Switch, options: &[], help: Some("The light on the camera"),
    read: |p| on_off(p, LED),
    plan: |c, v| one(Wire::Direct { cmd: LED as u16, value: v as i32, channel: c.channel }, vec![cp(LED, v)], LED, v),
};
/// S4: NotificationAiSwitchParser6027 v1, one bit per type, sent whole: 1350/6027 `{onoff}`.
const NOTIFY_TYPES: Spec = Spec {
    key: "notifyTypes", group: "Notifications", label: "Notify me about", kind: SettingKind::Flags, options: &NOTIFY_TYPES_S4, help: None,
    read: |p| num(p.get(&NOTIFY_ALL)),
    plan: |c, v| { let n = v & NOTIFY_MASK; one(Wire::Payload { cmd: NOTIFY_ALL, payload: j::json!({"onoff": n}), channel: c.channel, m_value3: 0 }, vec![cp(NOTIFY_ALL, n)], NOTIFY_ALL, n) },
};
/// Garage: the plain NotificationAiSwitchParser, one switch for all types: 1350/6027 `{value: 0|1}`.
const NOTIFY_GARAGE: Spec = Spec {
    key: "notifications", group: "Notifications", label: "Notifications", kind: SettingKind::Switch, options: &[], help: Some("Send this camera's notifications"),
    read: |p| on_off(p, NOTIFY_ALL),
    plan: |c, v| one(Wire::Payload { cmd: NOTIFY_ALL, payload: j::json!({"value": v}), channel: c.channel, m_value3: 0 }, vec![cp(NOTIFY_ALL, v)], NOTIFY_ALL, v),
};

static S4_SPECS: [Spec; 13] = [MOTION_6040, SENSITIVITY_S4, DETECTION_TYPES, CLIP_LENGTH, RETRIGGER_SPEC, END_CLIP_EARLY, PRE_RECORD_SPEC, AUDIO_RECORDING_SPEC, CONTINUOUS_SPEC, SNAPSHOT_SPEC, LIVE_RESOLUTION_S4, STATUS_LED, NOTIFY_TYPES];
static BATTERY_SPECS: [Spec; 10] = [MOTION_1011, SENSITIVITY_BATTERY, DETECTION_TYPES, CLIP_LENGTH, RETRIGGER_SPEC, END_CLIP_EARLY, PRE_RECORD_SPEC, AUDIO_RECORDING_SPEC, LIVE_RESOLUTION_1705, STATUS_LED];
static GARAGE_SPECS: [Spec; 9] = [MOTION_6040, SENSITIVITY_GARAGE, DETECTION_TYPES, CLIP_LENGTH, RETRIGGER_SPEC, END_CLIP_EARLY, AUDIO_RECORDING_SPEC, STATUS_LED, NOTIFY_GARAGE];

pub(crate) const S4: &str = "T8172";
pub(crate) const BATTERY: &str = "T8160";
pub(crate) const GARAGE: &str = "T8600";

pub(crate) fn family(model: &str) -> Option<&'static str> {
    let m = model.trim().to_uppercase();
    [S4, BATTERY, GARAGE].into_iter().find(|f| m.starts_with(f))
}

/// The settings eufy's plugin offers for this model, in page order.
pub(crate) fn specs(model: &str) -> &'static [Spec] {
    match family(model) { Some(S4) => &S4_SPECS, Some(BATTERY) => &BATTERY_SPECS, Some(GARAGE) => &GARAGE_SPECS, _ => &[] }
}

/// The model's settings with their current values; ones the camera reports no value for are left out.
pub(crate) fn settings(model: &str, p: &BTreeMap<i32, String>) -> Vec<CameraSetting> {
    specs(model).iter().map(|s| s.setting(p)).filter(|s| s.value.is_some()).collect()
}

pub(crate) fn plan(key: &str, value: i64, c: &Ctx) -> Result<Plan, Error> {
    let s = specs(&c.model).iter().find(|s| s.key == key).ok_or_else(|| Error::Other(format!("{key} can't be changed on a {}", c.model)))?;
    let ok = match s.kind {
        SettingKind::Choice => s.options.iter().any(|o| o.value == value),
        SettingKind::Switch => value == 0 || value == 1,
        SettingKind::Flags => value >= 0,
    };
    if !ok { return Err(Error::Other(format!("{}: {value} isn't a value it takes", s.label))); }
    Ok((s.plan)(c, value))
}

// ---- snooze (DeviceSnoozeTimeParser, the same in all three plugins) ------------------------------------------------

/// The lengths the app offers (minutes): 15 min, 30 min, 1 h, 2 h, 6 h, 12 h.
pub const SNOOZE_MINUTES: [i64; 6] = [15, 30, 60, 120, 360, 720];

pub(crate) fn can_snooze(model: &str) -> bool { family(model).is_some() }

/// 1271 as bare JSON on the camera's channel: `{account_id, snooze_time (s), startTime (epoch s), chime_onoff,
/// homebase_onoff, motion_notify_onoff}` (on/off as the SDK's capture of the app: motion notifications snoozed, the
/// chime and HomeBase not); cancel = `{account_id, snooze_time: 0}`. Cloud: 1271 = base64 of `{"snooze_time":N}`.
pub(crate) fn snooze_plan(c: &Ctx, minutes: i64) -> Result<Plan, Error> {
    if minutes != 0 && !SNOOZE_MINUTES.contains(&minutes) { return Err(Error::Other(format!("snooze for one of {SNOOZE_MINUTES:?} minutes (or 0 to cancel)"))); }
    let secs = minutes * 60;
    let fields = if secs == 0 { j::json!({"snooze_time": 0}) } else {
        j::json!({"snooze_time": secs, "startTime": c.now_sec, "chime_onoff": 0, "homebase_onoff": 0, "motion_notify_onoff": 1})
    };
    let held = if secs == 0 { String::new() } else { b64(j::json!({"snooze_time": secs, "startTime": c.now_sec}).to_string().as_bytes()) };
    Ok(Plan {
        wires: vec![Wire::Json { cmd: SNOOZE as u16, fields, channel: c.channel, account_key: "account_id" }],
        cloud: vec![cp(SNOOZE, b64(format!("{{\"snooze_time\":{secs}}}").as_bytes()))],
        table: vec![(SNOOZE, held)],
        check: None,
    })
}

/// The snooze a 1271 value describes (base64 or plain JSON), or None (none, or it has run out). As the plugin reads
/// it: a 10-digit `snooze_time` is the end time; else it's a length from `startTime`.
pub(crate) fn snooze_of(v: Option<&str>, now_sec: i64) -> Option<Snooze> {
    let t = v?.trim();
    if t.is_empty() { return None; }
    let text = if t.starts_with('{') { t.to_string() } else { String::from_utf8(base64_lenient(t)?).ok()?.replace('\0', "") };
    let o = j::parse(text.trim())?;
    let st = j::l(o.get("snooze_time"))?;
    let start = j::l(o.get("startTime"))?;
    let end = if st >= 1_000_000_000 { st } else { start + st };
    if start <= 0 || end <= start || end <= now_sec { return None; }
    Some(Snooze { start_sec: start, minutes: (end - start + 59) / 60 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(model: &str, ch: i32) -> Ctx { Ctx { model: model.into(), channel: ch, now_sec: 1_700_000_000, params: BTreeMap::new(), account: None } }
    fn cloud(p: &Plan) -> Vec<(i32, String)> { p.cloud.iter().map(|c| (c.ty, c.value.clone())).collect() }
    fn params(pairs: &[(i32, &str)]) -> BTreeMap<i32, String> { pairs.iter().map(|(k, v)| (*k, v.to_string())).collect() }

    #[test]
    fn s4_reads() {
        let p = params(&[(6040, "1"), (1210, "4"), (1298, "196623"), (1249, "60"), (1250, "5"), (1251, "0"), (6257, "1"), (1288, "0"), (6010, "1"), (1045, "0"), (6027, "518")]);
        let s = settings("T8172", &p);
        assert_eq!(s.iter().map(|x| x.key).collect::<Vec<_>>(), ["motionDetection", "sensitivity", "detectionTypes", "clipLength", "retrigger", "endClipEarly", "preRecord", "audioRecording", "continuous", "statusLed", "notifyTypes"]);
        let get = |k: &str| s.iter().find(|x| x.key == k).unwrap().clone();
        assert_eq!(get("sensitivity").value, Some(4));
        assert!(get("detectionTypes").has(3) && get("detectionTypes").has(8) && !get("detectionTypes").has(32768));
        assert_eq!(get("endClipEarly").value, Some(1));
        assert_eq!(get("audioRecording").value, Some(1));
        assert!(get("notifyTypes").has(512) && !get("notifyTypes").has(1));
        assert_eq!(get("statusLed").group, "Indicators");
    }

    #[test]
    fn unreported_settings_are_left_out() {
        assert_eq!(settings("T8160", &params(&[(1011, "1"), (1249, "60")])).iter().map(|x| x.key).collect::<Vec<_>>(), ["motionDetection", "clipLength"]);
        assert!(settings("T8506", &params(&[(1249, "60")])).is_empty());
    }

    #[test]
    fn s4_writes() {
        let c = ctx("T8172", 6);
        let p = plan("motionDetection", 0, &c).unwrap();
        assert_eq!(p.wires, vec![Wire::Control { command_type: 6040, data: j::json!({"status": 0}), channel: 6 }]);
        assert_eq!(cloud(&p), vec![(6040, "0".into())]);
        let p = plan("sensitivity", 6, &c).unwrap();
        assert_eq!(p.wires, vec![Wire::Direct { cmd: 1210, value: 6, channel: 6 }]);
        assert_eq!(cloud(&p), vec![(1210, "6".into()), (6070, "6".into())]);
        let p = plan("detectionTypes", 196623 | 32768, &c).unwrap();
        assert_eq!(p.wires, vec![Wire::Payload { cmd: 1298, payload: j::json!({"ai_detect_type": 229391, "channel": 6}), channel: 0, m_value3: 0 }]);
        assert_eq!(plan("clipLength", 120, &c).unwrap().wires, vec![Wire::Direct { cmd: 1249, value: 120, channel: 6 }]);
        assert_eq!(plan("retrigger", 10, &c).unwrap().wires, vec![Wire::Direct { cmd: 1250, value: 10, channel: 6 }]);
        let p = plan("endClipEarly", 1, &c).unwrap();
        assert_eq!(p.wires, vec![Wire::Direct { cmd: 1251, value: 0, channel: 6 }]);
        assert_eq!(cloud(&p), vec![(1251, "0".into())]);
        assert_eq!(plan("preRecord", 0, &c).unwrap().wires, vec![Wire::Payload { cmd: 6257, payload: j::json!({"value": 0}), channel: 6, m_value3: 0 }]);
        let p = plan("audioRecording", 0, &c).unwrap();
        assert_eq!(p.wires, vec![Wire::Payload { cmd: 1288, payload: j::json!({"record_mute": 1, "channel": 6}), channel: 6, m_value3: 0 }]);
        assert_eq!(cloud(&p), vec![(1288, "1".into())]);
        assert_eq!(plan("continuous", 1, &c).unwrap().wires, vec![Wire::Control { command_type: 6010, data: j::json!({"enable": 1}), channel: 6 }]);
        assert_eq!(plan("statusLed", 1, &c).unwrap().wires, vec![Wire::Direct { cmd: 1045, value: 1, channel: 6 }]);
        let p = plan("notifyTypes", 518 | 1, &c).unwrap();
        assert_eq!(p.wires, vec![Wire::Payload { cmd: 6027, payload: j::json!({"onoff": 519}), channel: 6, m_value3: 0 }]);
        assert_eq!(p.table, vec![(6027, "519".to_string())]);
    }

    #[test]
    fn battery_and_garage_writes() {
        let b = ctx("T8160", 1);
        assert_eq!(plan("motionDetection", 0, &b).unwrap().wires, vec![Wire::Direct { cmd: 1011, value: 0, channel: 1 }]);
        assert_eq!(cloud(&plan("sensitivity", 5, &b).unwrap()), vec![(1210, "5".into())]);
        assert!(plan("continuous", 1, &b).is_err());
        assert!(plan("notifyTypes", 1, &b).is_err());
        let g = ctx("T8600", 4);
        assert_eq!(plan("sensitivity", 3, &g).unwrap().wires, vec![Wire::Payload { cmd: 1276, payload: j::json!({"channel": 4, "sensitivity": 3}), channel: 4, m_value3: 0 }]);
        assert_eq!(plan("notifications", 1, &g).unwrap().wires, vec![Wire::Payload { cmd: 6027, payload: j::json!({"value": 1}), channel: 4, m_value3: 0 }]);
        assert!(plan("preRecord", 1, &g).is_err());
    }

    #[test]
    fn bad_values_are_refused() {
        let c = ctx("T8172", 6);
        assert!(plan("clipLength", 61, &c).is_err());
        assert!(plan("statusLed", 2, &c).is_err());
        assert!(plan("sensitivity", 8, &c).is_err());
    }

    #[test]
    fn snooze_writes_and_reads() {
        let c = ctx("T8172", 6);
        let p = snooze_plan(&c, 60).unwrap();
        let Wire::Json { cmd, fields, channel, .. } = &p.wires[0] else { panic!() };
        assert_eq!((*cmd, *channel), (1271, 6));
        assert_eq!(fields.to_string(), r#"{"snooze_time":3600,"startTime":1700000000,"chime_onoff":0,"homebase_onoff":0,"motion_notify_onoff":1}"#);
        assert_eq!(cloud(&p), vec![(1271, b64(br#"{"snooze_time":3600}"#))]);
        assert_eq!(snooze_of(Some(&p.table[0].1), 1_700_000_100).unwrap().until_sec(), 1_700_003_600);
        let p = snooze_plan(&c, 0).unwrap();
        let Wire::Json { fields, .. } = &p.wires[0] else { panic!() };
        assert_eq!(fields.to_string(), r#"{"snooze_time":0}"#);
        assert_eq!(p.cloud[0].value, "eyJzbm9vemVfdGltZSI6MH0=");
        assert!(snooze_plan(&c, 45).is_err());

        let now = 1_700_000_100;
        assert_eq!(snooze_of(Some(""), now), None);
        assert_eq!(snooze_of(Some(&b64(br#"{"snooze_time":3600}"#)), now), None);
        assert_eq!(snooze_of(Some(&b64(br#"{"snooze_time":1800,"startTime":1700000000}"#)), now).unwrap().until_sec(), 1_700_001_800);
        assert_eq!(snooze_of(Some(r#"{"snooze_time":1700007200,"startTime":1700000000}"#), now).unwrap().until_sec(), 1_700_007_200);
        assert_eq!(snooze_of(Some(&b64(br#"{"snooze_time":60,"startTime":1700000000}"#)), now), None);
    }

    fn value(model: &str, p: &BTreeMap<i32, String>, key: &str) -> Option<i64> { settings(model, p).into_iter().find(|s| s.key == key).and_then(|s| s.value) }

    #[test]
    fn live_resolution_s4() {
        // The S4's 2730 as it holds it: cur_mode 9 = the dual view, whose quality is mode_1's.
        let stored = b64(br#"{"mode_0":{"quality":0},"mode_1":{"quality":2},"cur_mode":9}"#);
        assert_eq!(value("T8172", &params(&[(2730, &stored)]), "liveResolution"), Some(2));
        let c = Ctx { model: "T8172".into(), channel: 6, now_sec: 1_700_000_000, params: params(&[(2730, &stored)]), account: None };
        let p = plan("liveResolution", 3, &c).unwrap();
        assert_eq!(p.wires, vec![Wire::Payload { cmd: 2730, payload: j::json!({"quality": 3, "mode": -1, "primary_view": -1}), channel: 6, m_value3: 0 }]);
        // Only the active mode's quality changes in the upload.
        let up = String::from_utf8(base64_lenient(&p.cloud[0].value).unwrap()).unwrap();
        assert!(up.contains(r#""mode_1":{"quality":3}"#) && up.contains(r#""mode_0":{"quality":0}"#) && up.contains(r#""cur_mode":9"#), "{up}");
        assert_eq!(p.table, vec![(2730, up)]);
        assert!(plan("liveResolution", 7, &ctx("T8172", 6)).is_err());
    }

    #[test]
    fn live_resolution_battery() {
        assert_eq!(value("T8160", &params(&[(1705, "7")]), "liveResolution"), Some(7));
        assert_eq!(value("T8160", &params(&[(1705, "0")]), "liveResolution"), Some(5));
        let p = plan("liveResolution", 10, &ctx("T8160", 3)).unwrap();
        assert_eq!(p.wires, vec![Wire::Direct { cmd: 1705, value: 10, channel: 3 }]);
        assert_eq!(cloud(&p), vec![(1705, "10".into())]);
    }

    #[test]
    fn snapshot() {
        assert_eq!(value("T8172", &params(&[(6453, r#"{"enable":1,"interval":600}"#)]), "snapshot"), Some(600));
        assert_eq!(snapshot_of(Some(&r#"{"enable":0,"interval":1800}"#.to_string())), Some(0));
        assert_eq!(snapshot_of(Some(&b64(br#"{"enable":1,"interval":900}"#))), Some(900));
        let p = plan("snapshot", 1800, &ctx("T8172", 6)).unwrap();
        assert_eq!(p.wires, vec![Wire::Payload { cmd: 6453, payload: j::json!({"enable": 1, "interval": 1800}), channel: 6, m_value3: 0 }]);
        assert_eq!(cloud(&p), vec![(6453, b64(br#"{"enable":1,"interval":1800}"#))]);
        let p = plan("snapshot", 0, &ctx("T8172", 6)).unwrap();
        assert_eq!(p.table, vec![(6453, r#"{"enable":0,"interval":1800}"#.to_string())]);
    }
}
