//! The contract between the app and the protocol core: a Rust rendering of `android/api/.../Api.kt` (read it for
//! the meaning of every field; the names map one to one, snake_case). The app and the media crate use only this
//! module's types plus [`crate::Backend`] / [`crate::Auth`].
//!
//! Times: epoch milliseconds unless the name says otherwise. Days are "yyyy-MM-dd" in the HomeBase's zone
//! ([`crate::home_time`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceKind { Camera, HomeBase, Lock, Other }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraState { On, Off, Offline }

/// A readable device property's value (the cloud's primitives).
#[derive(Clone, Debug, PartialEq)]
pub enum PropValue { Null, Bool(bool), Int(i64), Float(f64), Str(String) }

impl PropValue {
    pub fn as_i64(&self) -> Option<i64> {
        match self { PropValue::Int(v) => Some(*v), PropValue::Float(v) => Some(*v as i64), PropValue::Bool(b) => Some(*b as i64), _ => None }
    }
    pub fn as_bool(&self) -> Option<bool> { if let PropValue::Bool(b) = self { Some(*b) } else { None } }
    pub fn as_str(&self) -> Option<&str> { if let PropValue::Str(s) = self { Some(s) } else { None } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub sn: String,
    pub name: String,
    pub model: String,
    pub kind: DeviceKind,
    pub station_sn: Option<String>,
    pub channel: Option<i32>,
    pub capabilities: BTreeSet<String>,
    /// Readable properties by SDK-style name (battery, wifiRssi, enabled, nightVision, timeZone, continuousRecording, ...).
    pub props: BTreeMap<String, PropValue>,
}

impl Device {
    pub fn battery(&self) -> Option<i64> { self.props.get("battery").and_then(PropValue::as_i64) }
    pub fn wifi_rssi(&self) -> Option<i64> { self.props.get("wifiRssi").and_then(PropValue::as_i64) }
    pub fn state(&self) -> CameraState {
        if self.wifi_rssi().unwrap_or(0) <= -100 { CameraState::Offline }
        else if self.props.get("enabled").and_then(PropValue::as_bool) == Some(false) { CameraState::Off }
        else { CameraState::On }
    }
    pub fn has_ptz(&self) -> bool { self.capabilities.contains("ptz") }
    /// The eufyCam S4 (T8172): two lenses in one picture, and the pan/tilt extras built and measured on it alone
    /// (go-anywhere aim, tracking, linkage, calibration, cruise, default angle). Other pan/tilt cameras get the pad,
    /// zoom, turn speed and presets.
    pub fn dual_lens(&self) -> bool { crate::live::is_dual_lens_model(&self.model) }
    /// The HomeBase's time-zone rule (POSIX TZ), when the cloud record has one.
    pub fn time_zone(&self) -> Option<&str> { self.props.get("timeZone").and_then(PropValue::as_str) }
    pub fn can_switch_power(&self) -> bool { self.capabilities.contains("power") }
    /// A lock's state from its param 6000 ("lockState"): Some(true) locked ("4"), Some(false) unlocked ("3"), None
    /// unknown (anything else, or not a lock).
    pub fn lock_state(&self) -> Option<bool> {
        match self.props.get("lockState").and_then(PropValue::as_str).map(str::trim) {
            Some("4") => Some(true),
            Some("3") => Some(false),
            _ => None,
        }
    }
}

/// Which picture a dual-lens camera (S4, T8172) sends live. Other cameras ignore it. Ids ("both", "wide", "ptz",
/// "pip", "pipptz") are what the app stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Lens {
    /// Both lenses stacked (wide on top, PTZ below), 1280×1440.
    #[default]
    Both,
    /// The wide lens alone, 1280×720.
    Wide,
    /// The PTZ lens alone, 1280×720.
    Ptz,
    /// Picture-in-picture: the wide lens with the PTZ lens inset bottom-right (x, y 0.65–1.0), 1280×720.
    PipWide,
    /// Picture-in-picture: the PTZ lens with the wide lens inset top-left, 1280×720.
    PipPtz,
}

impl Lens {
    pub const ALL: [Lens; 5] = [Lens::Both, Lens::Wide, Lens::Ptz, Lens::PipWide, Lens::PipPtz];
    pub fn id(self) -> &'static str {
        match self { Lens::Both => "both", Lens::Wide => "wide", Lens::Ptz => "ptz", Lens::PipWide => "pip", Lens::PipPtz => "pipptz" }
    }
    /// From a stored id; anything unknown is [`Lens::Both`].
    pub fn from_id(s: &str) -> Lens { Lens::ALL.into_iter().find(|l| l.id() == s).unwrap_or(Lens::Both) }
    /// Where the PTZ lens sits inside a [`Lens::PipWide`] picture (fractions of the frame: x0, y0, x1, y1).
    pub const PIP_INSET: (f32, f32, f32, f32) = (0.65, 0.65, 1.0, 1.0);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoCodec { H264, H265 }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioCodec {
    /// An ADTS frame (header included).
    AacLc,
    /// One raw AAC-ELD access unit (no ADTS); eufy's fixed AudioSpecificConfig F8 F0 30 00 (16 kHz mono).
    AacEld,
    /// A-law bytes, 8 kHz mono.
    G711A,
}

/// Receives a stream's media. Called on a network thread: implementations must not block for long.
pub trait MediaSink: Send + Sync {
    /// One complete access unit, Annex-B. A keyframe carries its parameter sets (VPS/SPS/PPS).
    fn on_video(&self, codec: VideoCodec, keyframe: bool, timestamp_ms: i64, width: u32, height: u32, data: Vec<u8>);
    fn on_audio(&self, _timestamp_ms: i64, _data: Vec<u8>, _codec: AudioCodec) {}
    /// Before the first frame of a seek: drop anything queued from the old position.
    fn on_flush(&self) {}
    /// The stream ended (`None`: normally, e.g. the end of recorded footage).
    fn on_end(&self, _error: Option<String>) {}
}

/// An open stream. Dropping it (or [`StreamHandle::close`]) stops it.
pub trait StreamHandle: Send + Sync {
    /// Live: nothing. Playback: change position (epoch ms); `hold` shows one frame and pauses.
    fn seek(&self, _timestamp_ms: i64, _hold: bool) {}
    fn set_speed(&self, _speed: i32) {}
    fn set_audio(&self, _on: bool) {}
    fn pause(&self) {}
    fn resume(&self) {}
    fn close(&self);
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedEvent {
    pub id: String,
    pub sn: String,
    /// "yyyy-MM-dd HH:mm:ss", station local time.
    pub start: String,
    pub end: String,
    /// Seconds since the day's midnight.
    pub start_sec: i32,
    pub end_sec: i32,
    /// "person" | "vehicle" | "pet" | "motion" ...
    pub types: Vec<String>,
    /// Marked as a favourite (the row's `has_lock`).
    pub favorite: bool,
    /// The station's person ids recognised in it (its crops' `person_id`, named people and strangers alike).
    pub person_ids: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct LinkStats { pub route: Option<String>, pub rtt_ms: Option<i32>, pub sessions: i32, pub datagrams: i64, pub bytes: i64, pub gaps: i64 }

#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub label: String,
    /// "LAN" | "direct" | "relay" | None (still connecting)
    pub path: Option<String>,
    pub peer: Option<String>,
    pub connected_at_ms: i64,
    pub rtt_ms: Option<i32>,
    pub datagrams: i64,
    pub bytes: i64,
    pub gaps: i64,
    pub level2: bool,
}

#[derive(Clone, Debug)]
pub struct StationParam { pub id: i32, pub name: Option<String>, pub value: String, pub updated_sec: Option<i64> }

/// Secrets (keys, passwords, P2P ids, account details) are left out.
#[derive(Clone, Debug)]
pub struct StationDetails { pub sn: String, pub record: BTreeMap<String, String>, pub params: Vec<StationParam>, pub lan_ip: Option<String> }

#[derive(Clone, Debug)]
pub struct StorageDisk {
    pub kind: String,
    pub total_mb: Option<f64>,
    pub video_mb: Option<f64>,
    pub free_mb: Option<f64>,
    pub system_mb: Option<f64>,
    pub health: Option<i32>,
    pub work_status: Option<i32>,
    pub parted_status: Option<i32>,
    pub model: Option<String>,
    pub fields: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct StorageInfo { pub disks: Vec<StorageDisk>, pub raw: BTreeMap<String, String> }

/// `stage`: "looking" | "punching" | "relay" | "securing" | "connected"; `path`: "LAN" | "direct" | "relay".
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectStage { pub stage: String, pub path: Option<String> }

/// A stretch of 24/7 footage, unix seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range { pub start_sec: i64, pub end_sec: i64 }

#[derive(Clone, Debug)]
pub struct Picture { pub jpeg: Vec<u8>, /// "yyyy-MM-dd HH:mm:ss" station local, if known
    pub taken_at: Option<String> }

#[derive(Clone, Debug, PartialEq)]
pub enum PtzOp {
    /// "left" | "right" | "up" | "down"
    Move(String),
    Zoom(i32),
    Home,
    /// Moves to a preset WITHOUT overwriting it (never "goto" on the S4: it overwrites the slot).
    Preview(i32),
    /// 0..1 in the wide lens.
    Aim(f64, f64),
    /// Save the current position into slot `n` (0-based), overwriting it. Only ever on the user's explicit request.
    SavePreset(i32),
    /// Delete preset slot `n` (0-based). Only ever on the user's confirmed request.
    DeletePreset(i32),
    /// Make preset `n` the home (default) position. The camera takes it from where it is parked: go there first.
    SetHomePreset(i32),
    /// How fast a step turns: 1 slow, 3 mid, 5 fast.
    TurnSpeed(i32),
    /// The PTZ follows a person it detects on its own (`ai_tracking_status`).
    Tracking(bool),
    /// The PTZ turns to whatever the wide (bullet) lens detects.
    Linkage(bool),
    /// Cruise through the saved presets on its own.
    AutoCruise(bool),
    /// Play the cruise route once (moves).
    CruiseOnce,
    /// A 360° look around (moves).
    LookAround,
    /// Return to the default angle after being idle.
    DefaultAngle(bool),
    /// How long the camera stays idle before it returns (seconds: 10, 20, 40, 60, 120 or 300).
    DefaultAngleIdle(i32),
}

/// A saved PTZ position as the camera lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtzPreset {
    /// The slot, 0-based.
    pub id: i32,
    /// The slot holds a position.
    pub enabled: bool,
    /// The home position.
    pub is_default: bool,
    /// The optical zoom it was saved with (1–8).
    pub zoom: i32,
}

/// PTZ settings as the camera reports them in its params (None: not reported; the app shows its own last value).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PtzSettings {
    pub speed: Option<i32>,
    pub tracking: Option<bool>,
    pub linkage: Option<bool>,
    pub auto_cruise: Option<bool>,
    pub default_angle: Option<bool>,
    pub idle_seconds: Option<i32>,
}

/// How a pan/tilt calibration ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    /// The camera reported it done (`error_info` -503, eufy's "done").
    pub done: bool,
    /// The camera's `error_info`.
    pub code: Option<i64>,
    pub ms: u64,
}

#[derive(Clone, Debug)]
pub enum AuthState {
    SignedOut,
    Working,
    /// Show `image` (PNG/JPEG) and send the characters to [`crate::Auth::captcha`].
    NeedCaptcha { image: Vec<u8>, retry: bool },
    /// A one-time code was sent ("email" | "sms" | ...): send it to [`crate::Auth::verify`].
    NeedCode { method: Option<String> },
    SignedIn { email: Option<String> },
    Failed(String),
}

/// Where a signed-in session (tokens, keys) is kept between launches (the app's is DPAPI-encrypted).
pub trait SessionStore: Send + Sync {
    fn load(&self) -> Option<String>;
    fn save(&self, json: &str);
    fn clear(&self);
}

#[derive(Debug, Clone)]
pub enum Error {
    /// eufy rejected the session (another sign-in took the slot, a password change): sign in again.
    SessionExpired(String),
    /// Not signed in / no usable session.
    NotSignedIn,
    /// The HomeBase didn't answer in time.
    Timeout(String),
    /// Anything else (network, protocol, the station refused).
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::SessionExpired(m) => write!(f, "session expired: {m}"),
            Error::NotSignedIn => write!(f, "not signed in"),
            Error::Timeout(m) => write!(f, "timed out: {m}"),
            Error::Other(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// person id -> name.
pub type People = HashMap<String, String>;

/// A lock's auto-lock setting, as the lock reports it (its settings read, `GET_SETTINGS`).
#[derive(Clone, Debug, PartialEq)]
pub struct AutoLock {
    pub enabled: bool,
    pub delay_seconds: i32,
    /// Auto-lock only within a daily schedule (shown, not changed here).
    pub schedule: bool,
}

/// What a lock said to a lock / unlock / setting command.
#[derive(Clone, Debug, PartialEq)]
pub enum LockOutcome {
    /// The lock answered with status 0.
    Done,
    /// The lock answered with another status.
    Refused(i32),
    /// Sent (five times, as eufy's app does) but no answer came back: check the state.
    NoAnswer,
}

/// One person in the HomeBase's face roster. Names are personal: show them, never log or store them.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub id: String,
    /// The name given in the eufy app; None for an unnamed face (eufy's "StrangerN").
    pub name: Option<String>,
    /// When the station last updated this person or one of their faces ("yyyy-MM-dd HH:mm:ss", station local).
    pub last_seen: Option<String>,
    /// How many face pictures the station keeps for them.
    pub faces: usize,
    /// Whether a face picture can be fetched ([`crate::Backend::face_picture`]).
    pub has_picture: bool,
    /// When each kept face picture was taken ("yyyy-MM-dd HH:mm:ss", station local, newest first): the moments the
    /// station saw them, to find their events by (an event's crops rarely name the person on this firmware).
    pub seen_at: Vec<String>,
}

impl Person {
    pub fn is_stranger(&self) -> bool { self.name.is_none() }
}

/// How an event delete went: which ids the day re-read no longer lists, and which it still does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeleteOutcome {
    /// The HomeBase's result code for the command (None: it sent none).
    pub code: Option<i32>,
    pub removed: Vec<String>,
    pub remaining: Vec<String>,
}

/// One corner of an activity zone: fractions 0–1 of one lens's picture (x right, y down), whatever the picture's size
/// in pixels (Kotlin `ActivityZones.kt`; research/activity-zones.md).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZonePoint { pub x: f64, pub y: f64 }

/// One activity zone: a polygon, six corners as eufy's app makes them (four on some older cameras). Motion counts
/// only inside a camera's zones; with none, the whole picture is watched.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone { pub points: Vec<ZonePoint> }

/// Which lens a list of zones belongs to: the wide lens (or the only one), or the S4's PTZ lens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ZoneLens { Wide = 0, Ptz = 1 }

/// One editable list: a lens, and for the PTZ lens the preset position (0-based, as [`PtzPreset::id`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneList { pub lens: ZoneLens, pub position: Option<i32>, pub zones: Vec<Zone> }

impl ZoneList {
    /// "0" for the wide lens, "1:<position>" for a PTZ position: what an editor keys its drafts by.
    pub fn key(&self) -> String {
        match self.position { None => format!("{}", self.lens as i32), Some(p) => format!("{}:{p}", self.lens as i32) }
    }
}

/// What a camera's activity zones are now and what the editor may make.
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityZones {
    /// The wide (or only) lens's list first, then the PTZ lens's positions that hold zones.
    pub lists: Vec<ZoneList>,
    /// Most zones in one list.
    pub max_zones: usize,
    /// Corners of a new zone.
    pub sides: usize,
    /// The S4: zones on the PTZ lens, one list per preset position.
    pub per_position: bool,
    /// Where the values came from: true = the HomeBase's param table, false = eufy's cloud copy.
    pub from_station: bool,
}

impl ActivityZones {
    /// The list for (lens, position), or an empty one.
    pub fn list(&self, lens: ZoneLens, position: Option<i32>) -> ZoneList {
        self.lists.iter().find(|l| l.lens == lens && l.position == position).cloned().unwrap_or(ZoneList { lens, position, zones: vec![] })
    }
}
