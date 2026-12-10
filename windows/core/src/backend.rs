//! The native backend (Kotlin `DirectBackend.kt`): eufy cloud HTTPS for the session and device list, P2P (UDP) to the
//! HomeBase for everything else. Resumes a stored session; it never performs a password login by itself.
//!
//! Threading: the backend owns a tokio runtime ("eufy-core" threads). Every `async fn` spawns its work there and
//! awaits the result, so the app can await it from any executor (or block on it). Each P2P session has its own
//! "p2p-<label>" pump thread; live and event-clip sink callbacks come on it. 24/7 playback paces its frames on a
//! "pb-tick" thread, where its sink callbacks come from. Sinks must return quickly.

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddrV4;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::api::*;
use crate::bytes::{now_ms, tail4};
use crate::cloud::EufyCloud;
use crate::device_specs::{CameraSettings, Snooze};
use crate::devices::{self, DeviceInfo};
use crate::keys::{Dsk, KeyStore};
use crate::live::LiveStream;
use crate::p2p::{CloudLookup, P2PSession};
use crate::station_db::StationDb;
use crate::stations::{StationAddr, Stations};
use crate::{continuous, control, device_settings, event_playback, home_time, json as j, station_db, station_info, wire, Log};

/// A camera's notices being watched ([`Backend::watch_notices`]); dropping it ends the watch.
pub struct NoticeWatch { stop: Arc<AtomicBool> }
impl Drop for NoticeWatch { fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); } }

struct PowerOverride { on: bool, cloud_at_write: Option<PropValue>, at: Instant }
struct NameOverride { name: String, at: Instant }

pub(crate) struct Core {
    pub cloud: Arc<EufyCloud>,
    pub stations: Arc<Stations>,
    pub keys: Arc<KeyStore>,
    pub log: Log,
    pub rt: tokio::runtime::Handle,
    pub db: StationDb,
    infos: RwLock<Arc<Vec<DeviceInfo>>>,
    list_lock: tokio::sync::Mutex<()>,
    power_overrides: Mutex<HashMap<String, PowerOverride>>,
    name_overrides: Mutex<HashMap<String, NameOverride>>,
    dsk_jobs: Mutex<HashMap<String, tokio::sync::watch::Receiver<Option<Option<String>>>>>,
    store_settings_in_cloud: AtomicBool,
}

impl Core {
    fn with_overrides(&self, list: &[DeviceInfo]) -> Vec<DeviceInfo> {
        let mut out = list.to_vec();
        let mut po = self.power_overrides.lock().unwrap();
        let mut no = self.name_overrides.lock().unwrap();
        for i in out.iter_mut() {
            if let Some(o) = po.get(&i.device.sn) {
                let cloud = i.device.props.get("enabled").cloned();
                if cloud.as_ref().and_then(|c| c.as_bool()) == Some(o.on) || cloud != o.cloud_at_write || o.at.elapsed() > Duration::from_secs(600) {
                    po.remove(&i.device.sn);
                } else { i.device.props.insert("enabled".into(), PropValue::Bool(o.on)); }
            }
            if let Some(o) = no.get(&i.device.sn) {
                if i.device.name == o.name || o.at.elapsed() > Duration::from_secs(600) { no.remove(&i.device.sn); } else { i.device.name = o.name.clone(); }
            }
        }
        out
    }

    pub async fn device_infos(self: &Arc<Self>, refresh: bool) -> Result<Vec<DeviceInfo>> {
        let list = self.cloud_infos(refresh).await?;
        Ok(self.with_overrides(&list))
    }

    async fn cloud_infos(self: &Arc<Self>, refresh: bool) -> Result<Arc<Vec<DeviceInfo>>> {
        { let i = self.infos.read().unwrap(); if !refresh && !i.is_empty() { return Ok(i.clone()); } }
        let _g = self.list_lock.lock().await;
        { let i = self.infos.read().unwrap(); if !refresh && !i.is_empty() { return Ok(i.clone()); } }
        if self.cloud.session().is_none() { return Err(Error::NotSignedIn); }
        let list = Arc::new(devices::load(&self.cloud, true).await.map_err(Error::from)?);
        *self.infos.write().unwrap() = list.clone();
        home_time::set_from(&list.iter().map(|i| i.device.clone()).collect::<Vec<_>>());
        // Have each HomeBase's DSK key ready, so connecting from outside the LAN doesn't wait on it.
        let station_sns: std::collections::HashSet<&str> = list.iter().map(|i| i.station_sn.as_str()).collect();
        for d in list.iter() {
            if station_sns.contains(d.sn()) && d.p2p_did.is_some() && self.keys.dsk(d.sn()).map(|k| !k.usable() || k.stale()).unwrap_or(true) {
                self.fetch_dsk(d.sn(), j::s(d.raw.get("category")));
            }
        }
        Ok(list)
    }

    pub async fn info(self: &Arc<Self>, sn: &str) -> Result<DeviceInfo> {
        if let Some(i) = self.device_infos(false).await?.into_iter().find(|i| i.sn() == sn) { return Ok(i); }
        self.device_infos(true).await?.into_iter().find(|i| i.sn() == sn).ok_or_else(|| Error::Other(format!("no device …{}", tail4(sn))))
    }

    pub async fn station_addr(self: &Arc<Self>, sn: &str) -> Result<StationAddr> {
        let info = self.info(sn).await?;
        let st = info.station_sn.clone();
        let s = self.device_infos(false).await?.into_iter().find(|i| i.sn() == st).ok_or_else(|| Error::Other("the HomeBase is not in the device list".into()))?;
        let did = s.p2p_did.clone().ok_or_else(|| Error::Other("no P2P id for the HomeBase".into()))?;
        let admin = info.admin_user_id.clone().or(s.admin_user_id.clone()).or_else(|| self.cloud.session().map(|x| x.user_id)).ok_or_else(|| Error::Other("no account id".into()))?;
        let lan_ip = devices::freshest_lan_ip(&s.raw).and_then(|ip| ip.parse().ok());
        let cloud = self.cloud_lookup(&st, &s.raw).await;
        Ok(StationAddr { sn: st, p2p_did: did, lan_ip, admin_user_id: admin, cloud })
    }

    /// How to reach the station from anywhere: its DSK key and the lookup servers its `app_conn` names. A key kept from
    /// before is used until it expires (refreshed in the background once it's 12 h old); without one, waits ≤ 3 s.
    async fn cloud_lookup(self: &Arc<Self>, station_sn: &str, raw: &serde_json::Value) -> Option<CloudLookup> {
        let conn = j::s(raw.get("app_conn")).filter(|c| !c.is_empty()).or_else(|| j::s(raw.get("p2p_conn")).filter(|c| !c.is_empty()))?;
        let servers: Vec<SocketAddrV4> = wire::decode_cloud_ips(&conn).into_iter().map(|ip| SocketAddrV4::new(ip, wire::CLOUD_LOOKUP_PORT)).collect();
        if servers.is_empty() { return None; }
        let held = self.keys.dsk(station_sn).filter(|d| d.usable());
        if held.as_ref().map(|d| d.stale()).unwrap_or(false) { self.fetch_dsk(station_sn, j::s(raw.get("category"))); }
        let key = match held {
            Some(d) => d.key,
            None => {
                let mut rx = self.fetch_dsk(station_sn, j::s(raw.get("category")));
                let r = tokio::time::timeout(Duration::from_secs(3), rx.wait_for(|v| v.is_some())).await;
                match r { Ok(Ok(v)) => v.clone().flatten()?, _ => return None }
            }
        };
        Some(CloudLookup { dsk_key: key, servers })
    }

    /// One fetch at a time per station; the result is cached even if the asker stopped waiting.
    fn fetch_dsk(self: &Arc<Self>, station_sn: &str, category: Option<String>) -> tokio::sync::watch::Receiver<Option<Option<String>>> {
        let mut jobs = self.dsk_jobs.lock().unwrap();
        if let Some(rx) = jobs.get(station_sn) { if rx.borrow().is_none() { return rx.clone(); } }
        let (tx, rx) = tokio::sync::watch::channel(None);
        jobs.insert(station_sn.to_string(), rx.clone());
        let (me, sn) = (self.clone(), station_sn.to_string());
        self.rt.spawn(async move {
            let got = match me.cloud.dsk_key(&sn, category.as_deref()).await {
                Ok(Some((key, exp))) => {
                    me.keys.put_dsk(&sn, Dsk { key: key.clone(), at: now_ms(), expires: exp });
                    (me.log)(&format!("[remote] {}: reachable from outside the LAN (DSK key ready)", tail4(&sn)));
                    Some(key)
                }
                Ok(None) => { (me.log)(&format!("[remote] {}: the cloud gave no DSK key: LAN only", tail4(&sn))); None }
                Err(e) => { (me.log)(&format!("[remote] no DSK key for {}: {}", tail4(&sn), e.msg)); None }
            };
            let _ = tx.send(Some(got));
        });
        rx
    }

    pub async fn control_session(self: &Arc<Self>, sn: &str) -> Result<Arc<P2PSession>> {
        // An open session is used as it is: building the address first could wait up to 3 s on the cloud for a DSK
        // key (no key held), on every PTZ step or read.
        let st = self.info(sn).await?.station_sn.clone();
        if let Some(s) = self.stations.open_control_session(&st) { return Ok(s); }
        let addr = self.station_addr(sn).await?;
        self.stations.control_session(&addr).await
    }

    /// The camera's channel on its station: its HomeBase's, or (a camera that is its own station) its own, 0 when unstated.
    pub async fn camera_channel(self: &Arc<Self>, sn: &str) -> Result<u8> {
        let i = self.info(sn).await?;
        if !i.attached() { return Ok(i.channel.unwrap_or(0) as u8); }
        i.channel.map(|c| c as u8).ok_or_else(|| Error::Other(format!("no channel for {}", i.device.name)))
    }

    /// Store a setting the station just accepted in eufy's cloud copy too, as the eufy app does; otherwise a camera
    /// restart brings the old value back. In the background: a failed upload never fails the change itself; it's
    /// logged and tried once more 30 s later.
    fn store_in_cloud(self: &Arc<Self>, sn: &str, name: &str, value: &PropValue) {
        if !self.store_settings_in_cloud.load(Ordering::Relaxed) { return; }
        let (c, sn, name, value) = (self.clone(), sn.to_string(), name.to_string(), value.clone());
        self.rt.spawn(async move {
            let Ok(i) = c.info(&sn).await else { return };
            let Some(p) = control::cloud_param(&name, &value, &i.params) else { return };
            c.store_params_in_cloud(&sn, &name, vec![p]);
        });
    }

    /// [`Core::store_in_cloud`] for params already worked out (the camera settings' writes).
    fn store_params_in_cloud(self: &Arc<Self>, sn: &str, name: &str, params: Vec<crate::cloud::CloudParam>) {
        if !self.store_settings_in_cloud.load(Ordering::Relaxed) || params.is_empty() { return; }
        let (c, sn, name) = (self.clone(), sn.to_string(), name.to_string());
        self.rt.spawn(async move {
            let Ok(i) = c.info(&sn).await else { return };
            let ids = params.iter().map(|p| p.ty.to_string()).collect::<Vec<_>>().join(",");
            for attempt in 0..2 {
                match c.cloud.upload_devs_params(&sn, &i.station_sn, &params).await {
                    Ok(()) => { (c.log)(&format!("[control {}] {name} stored in the cloud (param {ids})", tail4(&sn))); return; }
                    Err(e) => {
                        (c.log)(&format!("[control {}] storing {name} in the cloud failed{}: {}", tail4(&sn), if attempt == 0 { ", trying again in 30 s" } else { " again; the camera has it, the cloud copy may not" }, e.msg));
                        if attempt == 0 { tokio::time::sleep(Duration::from_secs(30)).await; }
                    }
                }
            }
        });
    }

    fn station_of(&self, sn: &str) -> String {
        self.infos.read().unwrap().iter().find(|i| i.sn() == sn).map(|i| i.station_sn.clone()).unwrap_or_else(|| sn.to_string())
    }

    fn attached_stations(infos: &[DeviceInfo]) -> Vec<String> {
        let mut v: Vec<String> = infos.iter().filter(|i| i.attached()).map(|i| i.station_sn.clone()).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// The native backend. See the module docs for threading.
pub struct Backend {
    pub(crate) core: Arc<Core>,
    rt: Mutex<Option<tokio::runtime::Runtime>>,
}

impl Backend {
    /// `store`: the signed-in session; `remote_keys`: DSK + cipher keys kept between runs (DPAPI-encrypted by the app).
    pub fn new(store: Arc<dyn SessionStore>, remote_keys: Option<Arc<dyn SessionStore>>, log: Log) -> Backend {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("eufy-core").enable_all().build().expect("tokio runtime");
        let handle = rt.handle().clone();
        let cloud = Arc::new(EufyCloud::new(store, log.clone()));
        let keys = Arc::new(KeyStore::new(remote_keys));
        let stations = Stations::new(cloud.clone(), keys.clone(), log.clone(), handle.clone());
        let core = Arc::new(Core {
            cloud, stations, keys, log, rt: handle, db: StationDb::default(), infos: RwLock::new(Arc::new(Vec::new())),
            list_lock: tokio::sync::Mutex::new(()), power_overrides: Mutex::new(HashMap::new()), name_overrides: Mutex::new(HashMap::new()),
            dsk_jobs: Mutex::new(HashMap::new()), store_settings_in_cloud: AtomicBool::new(true),
        });
        Backend { core, rt: Mutex::new(Some(rt)) }
    }

    /// Run on the core's runtime and await from anywhere.
    pub(crate) async fn run<T: Send + 'static>(&self, f: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> {
        self.core.rt.spawn(f).await.map_err(|e| Error::Other(if e.is_cancelled() { "backend closed".into() } else { format!("task failed: {e}") }))?
    }

    /// Whether a usable stored session is held (no network).
    pub fn logged_in(&self) -> bool { self.core.cloud.logged_in() }

    pub async fn devices(&self, refresh: bool) -> Result<Vec<Device>> {
        let c = self.core.clone();
        self.run(async move { Ok(c.device_infos(refresh).await?.into_iter().map(|i| i.device).collect()) }).await
    }

    /// Optional: connect to every HomeBase now (control session + one warm media session), so the first command and
    /// the first live view skip the handshake. Safe to call repeatedly. (Addition to the contract.)
    pub async fn warm_up(&self) -> Result<()> {
        let c = self.core.clone();
        self.run(async move {
            let infos = c.device_infos(false).await?;
            for st in Core::attached_stations(&infos) {
                match c.station_addr(&st).await {
                    Ok(addr) => match c.stations.control_session(&addr).await {
                        Ok(_) => c.stations.prepare_spare(&addr),
                        Err(e) => (c.log)(&format!("[backend] warm-up of {} failed: {e}", tail4(&st))),
                    },
                    Err(e) => (c.log)(&format!("[backend] warm-up of {} failed: {e}", tail4(&st))),
                }
            }
            Ok(())
        }).await
    }

    /// Live view. `lens` picks the picture of a dual-lens S4 (T8172); every other camera gets today's start unchanged.
    pub fn live(&self, sn: &str, sink: Arc<dyn MediaSink>, audio: bool, lens: Lens) -> Box<dyn StreamHandle> {
        let h = Arc::new(LiveHandle { closed: AtomicBool::new(false), want_audio: AtomicBool::new(audio), stream: Mutex::new(None), task: Mutex::new(None) });
        let (c, sn, h2) = (self.core.clone(), sn.to_string(), h.clone());
        let task = self.core.rt.spawn(async move {
            let r = async {
                let i = c.info(&sn).await?;
                if i.device.kind != DeviceKind::Camera { return Err(Error::Other(format!("{} is not a camera", i.device.name))); }
                if i.device.props.get("enabled").and_then(|v| v.as_bool()) == Some(false) { return Err(Error::Other("the camera is switched off".into())); }
                let channel = c.camera_channel(&sn).await?;
                let t0 = Instant::now();
                // A camera that is its own station streams over its one session, as the SDK does (no second session,
                // no spare: a battery camera would stay awake for it); a HomeBase camera gets a session of its own.
                let own = !i.attached();
                let session = if own { c.control_session(&sn).await? } else {
                    let addr = c.station_addr(&sn).await?;
                    c.stations.media_session(&addr, &format!("{}/live", tail4(&sn))).await?
                };
                (c.log)(&format!("[live {}] {} session ready in {} ms", tail4(&sn), if own { "own" } else { "media" }, t0.elapsed().as_millis()));
                if h2.closed.load(Ordering::Acquire) { if !own { session.close("live closed before it started"); } return Ok(()); }
                let (rt, s2) = (c.rt.clone(), session.clone());
                // Let the stop be acknowledged before the session ends (a camera's own session stays: it is its control).
                let on_stopped: Box<dyn Fn() + Send + Sync> = Box::new(move || {
                    if own { return; }
                    let s = s2.clone();
                    rt.spawn(async move { tokio::time::sleep(Duration::from_millis(400)).await; s.close("live stream ended"); });
                });
                // Only the S4 takes lens fields (and needs them: its lens choice is sticky, so a plain start gets
                // whatever lens was asked for last, by anyone).
                let lens = crate::live::is_dual_lens_model(&i.device.model).then_some(lens);
                let ls = LiveStream::start(session, channel, sink.clone(), h2.want_audio.load(Ordering::Relaxed), lens, own, c.log.clone(), c.rt.clone(), on_stopped);
                *h2.stream.lock().unwrap() = Some(ls.clone());
                if h2.closed.load(Ordering::Acquire) { ls.stop(); }
                Ok(())
            }.await;
            if let Err(e) = r {
                (c.log)(&format!("[live {}] failed to start: {e}", tail4(&sn)));
                if !h2.closed.load(Ordering::Acquire) { sink.on_end(Some(e.to_string())); }
            }
        });
        *h.task.lock().unwrap() = Some(task.abort_handle());
        Box::new(LiveBox(h))
    }

    /// 24/7 footage from `begin_sec` (unix seconds).
    pub fn playback(&self, sn: &str, begin_sec: i64, sink: Arc<dyn MediaSink>, speed: i32, audio: bool) -> Box<dyn StreamHandle> {
        continuous::open(&self.core, sn, begin_sec, sink, speed, audio)
    }

    /// One event recording, delivered as frames with their recorded timestamps, as fast as it arrives.
    pub fn event_playback(&self, sn: &str, event_id: &str, sink: Arc<dyn MediaSink>) -> Box<dyn StreamHandle> {
        event_playback::open(&self.core, sn, event_id, sink)
    }

    pub async fn continuous_ranges(&self, sn: &str, from_sec: i64, to_sec: i64) -> Result<Vec<Range>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { continuous::ranges(&c, &sn, from_sec, to_sec).await }).await
    }

    /// That day's finished event recordings, oldest first (`day` = "yyyy-MM-dd"); `fresh` skips the cache.
    pub async fn events(&self, sn: &str, day: &str, fresh: bool) -> Result<Vec<RecordedEvent>> {
        let (c, sn, day) = (self.core.clone(), sn.to_string(), day.to_string());
        self.run(async move { station_db::events(&c, &sn, &day, fresh).await }).await
    }

    pub async fn people(&self, sn: &str) -> Result<People> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { station_db::people(&c, &sn).await }).await
    }

    pub async fn latest_picture(&self, sn: &str) -> Result<Option<Picture>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { station_db::latest_picture(&c, &sn).await }).await
    }

    pub async fn event_picture(&self, sn: &str, event_id: &str) -> Result<Option<Picture>> {
        let (c, sn, id) = (self.core.clone(), sn.to_string(), event_id.to_string());
        self.run(async move { station_db::event_picture(&c, &sn, &id).await }).await
    }

    /// Not available on this firmware without side effects (6249 may store a file): always None, as on Android.
    pub async fn snapshot(&self, _sn: &str) -> Result<Option<Picture>> { Ok(None) }

    pub async fn station_details(&self, sn: &str) -> Result<Option<StationDetails>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { let st = c.info(&sn).await?.station_sn; Ok(Some(station_info::details(&c.info(&st).await?))) }).await
    }

    pub async fn device_details(&self, sn: &str) -> Result<Option<StationDetails>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { Ok(Some(station_info::details(&c.info(&sn).await?))) }).await
    }

    /// A station's storage (read-only; `fresh` skips the 30 s cache).
    pub async fn storage_info(&self, sn: &str, fresh: bool) -> Result<Option<StorageInfo>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { station_info::storage(&c, &sn, fresh).await.map(Some) }).await
    }

    /// Read-only diagnostics for a camera and its HomeBase (probe use): label → answers. See `diag.rs`.
    pub async fn diagnostics(&self, camera_sn: &str) -> Result<Vec<(String, Vec<String>)>> {
        let (c, sn) = (self.core.clone(), camera_sn.to_string());
        self.run(async move { Ok(crate::diag::reads(&c, &sn).await) }).await
    }

    /// Rename a camera (the HomeBase passes the new name on to eufy's cloud). Only on the user's explicit request.
    pub async fn rename_device(&self, sn: &str, name: &str) -> Result<()> {
        let (c, sn, name) = (self.core.clone(), sn.to_string(), name.to_string());
        self.run(async move {
            control::rename(&c, &sn, &name).await?;
            c.name_overrides.lock().unwrap().insert(sn.clone(), NameOverride { name: name.trim().to_string(), at: Instant::now() });
            (c.log)(&format!("[control {}] renamed", tail4(&sn)));
            Ok(())
        }).await
    }

    pub async fn ptz(&self, sn: &str, op: PtzOp) -> Result<()> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { control::ptz(&c, &sn, op).await }).await
    }

    /// The camera's saved PTZ presets as the station lists them (read-only query; JSON objects with `index`/`name`…).
    /// (Addition to the contract.)
    pub async fn ptz_presets(&self, sn: &str) -> Result<Vec<String>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { Ok(control::presets(&c, &sn).await?.into_iter().map(|v| v.to_string()).collect()) }).await
    }

    /// Move to preset `preset` (None: home) at the zoom it was saved with; returns that zoom (1–8). `current`: the
    /// zoom the camera last reported (the zoom is sent, before the move, only when it differs). (Addition to the
    /// contract.)
    pub async fn go_to_preset(&self, sn: &str, preset: Option<i32>, current: Option<i32>) -> Result<i32> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { control::go_to_preset(&c, &sn, preset, current).await }).await
    }

    /// The camera's saved presets, parsed (read-only query). (Addition to the contract.)
    pub async fn ptz_preset_list(&self, sn: &str) -> Result<Vec<PtzPreset>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { control::preset_list(&c, &sn).await }).await
    }

    /// A preset's picture (1700 / 6097, read-only); None when the camera has none. (Addition to the contract.)
    pub async fn preset_picture(&self, sn: &str, preset: i32) -> Result<Option<Picture>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { control::preset_picture(&c, &sn, preset).await }).await
    }

    /// The PTZ settings the camera reports in its params (None: not reported). (Addition to the contract.)
    pub async fn ptz_settings(&self, sn: &str) -> Result<PtzSettings> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { Ok(control::ptz_settings_of(&c.info(&sn).await?.params)) }).await
    }

    /// Watch a camera's JSON notices (`{cmd, payload}` frames on its channel, e.g. 6203 the zoom it's at) on every
    /// open session to its HomeBase, sessions opened later included; `cb(command_id, cmd, payload)` runs on a
    /// network thread, so it must be quick. A notice arriving on two sessions is passed on once. Read-only; it lasts
    /// while the returned watch is held. (Addition to the contract.)
    pub fn watch_notices(&self, sn: &str, cb: Arc<dyn Fn(u16, i32, &serde_json::Value) + Send + Sync>) -> NoticeWatch {
        let stop = Arc::new(AtomicBool::new(false));
        let (c, sn, st) = (self.core.clone(), sn.to_string(), stop.clone());
        self.core.rt.spawn(async move {
            let Ok(ch) = c.camera_channel(&sn).await else { return };
            let station = c.station_of(&sn);
            let last: Arc<Mutex<(String, Instant)>> = Arc::new(Mutex::new((String::new(), Instant::now())));
            let mut held: Vec<(std::sync::Weak<P2PSession>, crate::p2p::ListenerGuard)> = Vec::new();
            while !st.load(Ordering::Relaxed) {
                held.retain(|(w, _)| w.upgrade().is_some_and(|s| !s.is_closed()));
                for s in c.stations.sessions_of(&station) {
                    if held.iter().any(|(w, _)| w.upgrade().is_some_and(|x| Arc::ptr_eq(&x, &s))) { continue; }
                    let (cb, last, st2) = (cb.clone(), last.clone(), st.clone());
                    let g = s.add_frame_listener(Arc::new(move |f: &crate::p2p::P2PFrame| {
                        if f.channel != ch || st2.load(Ordering::Relaxed) { return; }
                        let Some(cmd) = j::i(f.j("cmd")) else { return };
                        let payload = f.j("payload").cloned().unwrap_or(serde_json::Value::Null);
                        let key = format!("{}|{cmd}|{payload}", f.command_id);
                        {
                            let mut l = last.lock().unwrap();
                            if l.0 == key && l.1.elapsed() < Duration::from_millis(500) { return; }
                            *l = (key, Instant::now());
                        }
                        cb(f.command_id, cmd as i32, &payload);
                    }));
                    held.push((Arc::downgrade(&s), g));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        NoticeWatch { stop }
    }

    /// Calibrate the pan/tilt motors (the camera sweeps for up to a minute). Only on the user's confirmed request.
    /// (Addition to the contract.)
    pub async fn calibrate_ptz(&self, sn: &str) -> Result<Calibration> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { control::calibrate(&c, &sn).await }).await
    }

    /// Change a device setting and wait until the station confirms it: `nightVision` (Int), `enabled` (Bool).
    pub async fn set_property(&self, sn: &str, name: &str, value: PropValue) -> Result<()> {
        let (c, sn, name) = (self.core.clone(), sn.to_string(), name.to_string());
        self.run(async move {
            control::set_property(&c, &sn, &name, &value).await?;
            c.store_in_cloud(&sn, &name, &value);
            if name == "enabled" {
                let on = control::as_on(&value)?;
                let cloud = c.cloud_infos(false).await?.iter().find(|i| i.sn() == sn).and_then(|i| i.device.props.get("enabled").cloned());
                c.power_overrides.lock().unwrap().insert(sn.clone(), PowerOverride { on, cloud_at_write: cloud, at: Instant::now() });
                (c.log)(&format!("[control {}] switched {}", tail4(&sn), if on { "on" } else { "off" }));
            }
            Ok(())
        }).await
    }

    /// The camera page's settings (Detection · Recording · Indicators · Notifications), the snooze and whether the
    /// signal test is offered; `fresh` asks the HomeBase for its param table again. None: not offered for this device.
    pub async fn camera_settings(&self, sn: &str, fresh: bool) -> Result<Option<CameraSettings>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { device_settings::read(&c, &sn, fresh).await }).await
    }

    /// Change one [`CameraSetting`] (by key) and wait until the station confirms it; then store it in the cloud copy.
    /// Only on the user's change on the camera page.
    pub async fn set_camera_setting(&self, sn: &str, key: &str, value: i64) -> Result<()> {
        let (c, sn, key) = (self.core.clone(), sn.to_string(), key.to_string());
        self.run(async move {
            let cloud = device_settings::set(&c, &sn, &key, value).await?;
            c.store_params_in_cloud(&sn, &key, cloud);
            Ok(())
        }).await
    }

    /// Snooze the camera's notifications for `minutes` (0 cancels); returns the snooze now in force. User's tap only.
    pub async fn snooze(&self, sn: &str, minutes: i64) -> Result<Option<Snooze>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move {
            let (snooze, cloud) = device_settings::snooze(&c, &sn, minutes).await?;
            c.store_params_in_cloud(&sn, "snooze", cloud);
            Ok(snooze)
        }).await
    }

    /// The S4's Wi-Fi signal test (read-only): dBm measured after ~11 s; `first` gets the quick first answer.
    pub async fn wifi_signal_test(&self, sn: &str, first: impl Fn(i64) + Send + 'static) -> Result<i64> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { device_settings::signal_test(&c, &sn, first).await }).await
    }

    /// The camera's activity zones (where motion counts; none = the whole picture); `fresh` asks the HomeBase for its
    /// param table again. None: not offered for this device.
    pub async fn activity_zones(&self, sn: &str, fresh: bool) -> Result<Option<ActivityZones>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { device_settings::zones(&c, &sn, fresh).await }).await
    }

    /// Replace one list of activity zones (an empty list watches the whole picture) and wait until the station
    /// confirms it; then store it in the cloud copy. Only on the user's Save in the zone editor.
    pub async fn set_activity_zones(&self, sn: &str, list: ZoneList) -> Result<()> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move {
            let cloud = device_settings::set_zones(&c, &sn, &list).await?;
            c.store_params_in_cloud(&sn, "activity zones", cloud);
            Ok(())
        }).await
    }

    /// Whether a confirmed setting write is also stored in eufy's cloud copy (default on). (Addition to the contract.)
    pub fn set_store_settings_in_cloud(&self, on: bool) { self.core.store_settings_in_cloud.store(on, Ordering::Relaxed); }

    /// How the app reaches this camera's HomeBase now: "local" | "remote" | "relay" | None.
    pub fn route(&self, sn: &str) -> Option<String> {
        match self.core.stations.path(&self.core.station_of(sn))? { "LAN" => Some("local".into()), "direct" => Some("remote".into()), "relay" => Some("relay".into()), _ => None }
    }

    pub fn link_stats(&self, sn: &str) -> Option<LinkStats> {
        let ss = self.core.stations.sessions_of(&self.core.station_of(sn));
        Some(LinkStats {
            route: self.route(sn),
            rtt_ms: ss.iter().filter_map(|s| s.rtt_ms()).min(),
            sessions: ss.len() as i32,
            datagrams: ss.iter().map(|s| s.rx_datagrams.load(Ordering::Relaxed) as i64).sum(),
            bytes: ss.iter().map(|s| s.rx_bytes.load(Ordering::Relaxed) as i64).sum(),
            gaps: ss.iter().map(|s| s.gaps_skipped.load(Ordering::Relaxed) as i64).sum(),
        })
    }

    /// A stream stopped arriving although its connection looks up: new sessions from here on.
    pub fn link_stalled(&self, sn: &str) {
        (self.core.log)(&format!("[backend] stream from {} stalled: new sessions from here on", tail4(sn)));
        self.core.stations.retire("a stream stalled on it");
    }

    pub fn connect_stage(&self, sn: &str) -> Option<ConnectStage> {
        let (stage, path) = self.core.stations.connect_stage(&self.core.station_of(sn))?;
        Some(ConnectStage { stage: stage.into(), path: path.map(str::to_string) })
    }

    pub fn sessions(&self, sn: &str) -> Vec<SessionInfo> {
        let mut ss = self.core.stations.sessions_of(&self.core.station_of(sn));
        ss.sort_by_key(|s| s.created_at_ms());
        ss.iter().map(|s| SessionInfo {
            label: s.label.clone(), path: s.path().map(str::to_string), peer: s.peer().map(|p| p.to_string()),
            connected_at_ms: s.connected_at_ms(), rtt_ms: s.rtt_ms(), datagrams: s.rx_datagrams.load(Ordering::Relaxed) as i64,
            bytes: s.rx_bytes.load(Ordering::Relaxed) as i64, gaps: s.gaps_skipped.load(Ordering::Relaxed) as i64, level2: s.has_level2_key(),
        }).collect()
    }

    /// The PC changed networks: connect over the new one now and let the old sessions finish handing over.
    pub fn network_changed(&self) {
        self.core.stations.retire("the network changed");
        self.resume();
    }

    /// The app was minimised for a while: drop the HomeBase sessions (the next call reconnects).
    pub fn pause(&self) { self.core.stations.close_sessions("the app went to the background"); }

    /// Back in front: reconnect the control sessions ahead of the first click (no warm media session).
    pub fn resume(&self) {
        let c = self.core.clone();
        self.core.rt.spawn(async move {
            let Ok(infos) = c.device_infos(false).await else { return };
            for st in Core::attached_stations(&infos) {
                if let Err(e) = async { let a = c.station_addr(&st).await?; c.stations.control_session(&a).await }.await {
                    (c.log)(&format!("[backend] reconnect to {} failed: {e}", tail4(&st)));
                }
            }
        });
    }

    pub fn close(&self) {
        self.core.stations.close_all();
        if let Some(rt) = self.rt.lock().unwrap().take() { rt.shutdown_background(); }
    }

    /// Probe/diagnostics: open (or reuse) the control session to `sn`'s HomeBase; returns (path, ms, level-2).
    #[doc(hidden)]
    pub async fn probe_connect(&self, sn: &str) -> Result<(Option<String>, u128, bool)> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move {
            let t0 = Instant::now();
            let s = c.control_session(&sn).await?;
            Ok((s.path().map(str::to_string), t0.elapsed().as_millis(), s.has_level2_key()))
        }).await
    }

    /// Probe/diagnostics: the LAN address the cloud record gives for `sn`'s HomeBase.
    #[doc(hidden)]
    pub async fn probe_lan_ip(&self, sn: &str) -> Result<Option<String>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { let st = c.info(&sn).await?.station_sn; Ok(devices::freshest_lan_ip(&c.info(&st).await?.raw)) }).await
    }
}

impl Drop for Backend { fn drop(&mut self) { self.close(); } }

struct LiveHandle {
    closed: AtomicBool,
    want_audio: AtomicBool,
    stream: Mutex<Option<Arc<LiveStream>>>,
    task: Mutex<Option<tokio::task::AbortHandle>>,
}

impl LiveHandle {
    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) { return; }
        match self.stream.lock().unwrap().clone() {
            Some(s) => s.stop(),
            // Still connecting: cancel it (a session being connected is closed with it).
            None => if let Some(t) = self.task.lock().unwrap().take() { t.abort(); },
        }
    }
}

struct LiveBox(Arc<LiveHandle>);

impl StreamHandle for LiveBox {
    fn set_audio(&self, on: bool) {
        self.0.want_audio.store(on, Ordering::Relaxed);
        if let Some(s) = self.0.stream.lock().unwrap().as_ref() { s.audio.store(on, Ordering::Relaxed); }
    }
    fn close(&self) { self.0.close(); }
}

impl Drop for LiveBox { fn drop(&mut self) { self.0.close(); } }
