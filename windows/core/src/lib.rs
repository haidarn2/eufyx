//! eufy-core: the eufy cloud + HomeBase P2P protocol for eufyX on Windows, ported from the Android app's Kotlin core
//! (`android/core`, itself ported from @mega-yfue/eufy-sdk, Apache-2.0; see android/core NOTICE / PROTOCOL.md).
//!
//! The app talks only to [`api`] types and these two entry points ([`Backend`], [`Auth`]):
//!
//! ```ignore
//! // Blocking-free: async methods run on the core's own tokio runtime (await them from any executor);
//! // live / event-clip sink callbacks arrive on the session's "p2p-*" pump thread, 24/7 ones on a "pb-tick" thread.
//! impl Backend {
//!     pub fn new(store: Arc<dyn SessionStore>, remote_keys: Option<Arc<dyn SessionStore>>, log: Log) -> Backend;
//!     pub fn logged_in(&self) -> bool;
//!     pub async fn devices(&self, refresh: bool) -> Result<Vec<Device>>;
//!     pub fn live(&self, sn: &str, sink: Arc<dyn MediaSink>, audio: bool, lens: Lens) -> Box<dyn StreamHandle>; // lens: S4 only
//!     pub fn playback(&self, sn: &str, begin_sec: i64, sink: Arc<dyn MediaSink>, speed: i32, audio: bool) -> Box<dyn StreamHandle>;
//!     pub fn event_playback(&self, sn: &str, event_id: &str, sink: Arc<dyn MediaSink>) -> Box<dyn StreamHandle>;
//!     pub async fn continuous_ranges(&self, sn: &str, from_sec: i64, to_sec: i64) -> Result<Vec<Range>>;
//!     pub async fn events(&self, sn: &str, day: &str, fresh: bool) -> Result<Vec<RecordedEvent>>;
//!     pub async fn people(&self, sn: &str) -> Result<People>;
//!     pub async fn faces(&self, sn: &str, fresh: bool) -> Result<Vec<Person>>;           // the face roster (read)
//!     pub async fn face_picture(&self, sn: &str, person_id: &str) -> Result<Option<Picture>>;
//!     pub async fn set_favorite(&self, sn: &str, event_id: &str, favorite: bool) -> Result<bool>;
//!     pub async fn delete_events(&self, sn: &str, event_ids: &[String]) -> Result<DeleteOutcome>;
//!     pub async fn lock_door(&self, sn: &str, lock: bool) -> Result<LockOutcome>;       // T8506, own P2P session
//!     pub async fn auto_lock(&self, sn: &str) -> Result<AutoLock>;                        // read from the lock
//!     pub async fn set_auto_lock(&self, sn: &str, enabled: bool, delay_seconds: i32) -> Result<LockOutcome>;
//!     pub async fn latest_picture(&self, sn: &str) -> Result<Option<Picture>>;
//!     pub async fn event_picture(&self, sn: &str, event_id: &str) -> Result<Option<Picture>>;
//!     pub async fn snapshot(&self, sn: &str) -> Result<Option<Picture>>;
//!     pub async fn station_details(&self, sn: &str) -> Result<Option<StationDetails>>;
//!     pub async fn device_details(&self, sn: &str) -> Result<Option<StationDetails>>;
//!     pub async fn storage_info(&self, sn: &str, fresh: bool) -> Result<Option<StorageInfo>>;
//!     pub async fn rename_device(&self, sn: &str, name: &str) -> Result<()>;
//!     pub async fn ptz(&self, sn: &str, op: PtzOp) -> Result<()>;
//!     pub async fn ptz_presets(&self, sn: &str) -> Result<Vec<String>>;          // raw 6034 points
//!     pub async fn ptz_preset_list(&self, sn: &str) -> Result<Vec<PtzPreset>>;
//!     pub async fn go_to_preset(&self, sn: &str, preset: Option<i32>, current: Option<i32>) -> Result<i32>; // saved zoom (if not current) + preview 6035
//!     pub async fn preset_picture(&self, sn: &str, preset: i32) -> Result<Option<Picture>>; // 6097 read
//!     pub async fn ptz_settings(&self, sn: &str) -> Result<PtzSettings>;          // from the camera's params
//!     pub async fn calibrate_ptz(&self, sn: &str) -> Result<Calibration>;         // 6251, up to 70 s
//!     pub async fn set_property(&self, sn: &str, name: &str, value: PropValue) -> Result<()>;
//!     pub async fn camera_settings(&self, sn: &str, fresh: bool) -> Result<Option<CameraSettings>>; // table, else cloud
//!     pub async fn set_camera_setting(&self, sn: &str, key: &str, value: i64) -> Result<()>;      // P2P, ack, cloud
//!     pub async fn snooze(&self, sn: &str, minutes: i64) -> Result<Option<Snooze>>;              // 0 = cancel
//!     pub async fn wifi_signal_test(&self, sn: &str, first: impl Fn(i64)) -> Result<i64>;        // S4 1405, read-only
//!     pub async fn activity_zones(&self, sn: &str, fresh: bool) -> Result<Option<ActivityZones>>; // table, else cloud
//!     pub async fn set_activity_zones(&self, sn: &str, list: ZoneList) -> Result<()>;            // P2P, ack, cloud
//!     pub fn route(&self, sn: &str) -> Option<String>;
//!     pub fn link_stats(&self, sn: &str) -> Option<LinkStats>;
//!     pub fn link_stalled(&self, sn: &str);
//!     pub fn connect_stage(&self, sn: &str) -> Option<ConnectStage>;
//!     pub fn sessions(&self, sn: &str) -> Vec<SessionInfo>;
//!     pub fn network_changed(&self);
//!     pub fn pause(&self);   // app minimised for a while: drop HomeBase sessions
//!     pub fn resume(&self);
//!     pub fn close(&self);
//! }
//! impl Auth {
//!     pub fn new(store: Arc<dyn SessionStore>, log: Log) -> Auth;
//!     pub async fn resume(&self) -> AuthState;
//!     pub async fn sign_in(&self, email: &str, password: &str, country: &str) -> AuthState;
//!     pub async fn captcha(&self, answer: &str) -> AuthState;
//!     pub async fn verify(&self, code: &str) -> AuthState;
//!     pub async fn sign_out(&self);
//!     pub fn set_sign_in_model(&self, model_type: &str); // "PHONE" | "PAD" (default) | "WEB"
//! }
//! ```

pub mod api;
pub mod geo;
pub mod home_time;
pub mod session;
mod auth;
mod backend;
mod bytes;
mod cloud;
mod continuous;
mod control;
mod crypto;
mod device_settings;
mod device_specs;
mod diag;
mod devices;
mod event_edit;
mod event_playback;
mod faces;
mod json;
mod keys;
mod lan_turn;
mod live;
mod locks;
mod media;
mod p2p;
mod param_tables;
mod properties;
pub mod push;
mod station_db;
mod station_info;
mod station_table;
mod stations;
mod wire;
mod zone_specs;

pub use api::*;
pub use auth::Auth;
pub use backend::{Backend, NoticeWatch};
pub use device_specs::{CameraSetting, CameraSettings, SettingKind, SettingOption, Snooze};
pub use bytes::mask;
pub use session::{EufySession, FileSessionStore, MemorySessionStore};

/// The error 24/7 playback ends with when the HomeBase stopped answering on its connection: reopen the stream.
pub const PLAYBACK_STUCK: &str = continuous::STUCK;

/// Where core logs go (camera names, paths: the app only enables it in debug builds / with EUFYX_LOG=1).
pub type Log = std::sync::Arc<dyn Fn(&str) + Send + Sync>;
