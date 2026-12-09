//! Event pushes on the desktop (the Android app's old `PushReceiver`, before it moved to Play services): register as
//! eufy's Android app with Google (kept between runs in `creds`), give eufy the token, and hold Google's MCS
//! connection. Each event push goes to the [`PushHandler`] with the device it's for and its picture.
//!
//! eufy keeps one push registration per sign-in (the latest wins), so this registers under the app's own sign-in.
//!
//! ```ignore
//! let push = PushService::start(session_store, creds_store, log, handler); // its own small runtime
//! push.reconnect_now();   // the network changed
//! drop(push);             // stops it; PushService::forget(&creds_store) on sign-out
//! ```

mod events;
mod fcm;
mod mcs;
mod proto;

pub use events::{decode_picture, describe, kind_of, mask_serials, parse, PushEvent, PushMessage};
pub use fcm::PushCreds;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{watch, Notify};

use crate::api::SessionStore;
use crate::bytes::{now_ms, tail4};
use crate::cloud::EufyCloud;
use crate::json as j;
use crate::Log;

/// A token is asked for again after this long (Google may drop old ones); eufy gets it on every start.
const TOKEN_MAX_AGE_MS: i64 = 7 * 24 * 3600_000;

/// What a notification needs to know about the device a push is for.
#[derive(Clone, Debug)]
pub struct PushDevice {
    pub sn: String,
    pub name: String,
    pub station_sn: String,
    pub p2p_did: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PushState {
    Off,
    /// Registering, or (re)connecting to Google.
    Connecting,
    On,
    /// The last attempt failed (why); it tries again.
    Failed(String),
}

pub trait PushHandler: Send + Sync + 'static {
    fn state(&self, s: PushState);
    /// Whether this event is wanted (asked before its picture is fetched).
    fn wanted(&self, e: &PushEvent, d: Option<&PushDevice>) -> bool;
    /// An event to show: its device when known, its picture (unwrapped) when eufy sent one and it came in time.
    fn event(&self, e: PushEvent, d: Option<PushDevice>, picture: Option<Vec<u8>>);
    /// Whether notifications show the event's picture (false: it isn't downloaded at all).
    fn wants_picture(&self) -> bool { true }
}

struct Inner {
    cloud: EufyCloud,
    creds_store: Arc<dyn SessionStore>,
    log: Log,
    handler: Arc<dyn PushHandler>,
    devices: RwLock<(HashMap<String, PushDevice>, i64)>,
    recent: Mutex<HashMap<String, i64>>,
    saved: Mutex<Option<(PushCreds, Vec<String>)>>,
}

/// The running push receiver. Dropping it stops it.
pub struct PushService {
    rt: Option<tokio::runtime::Runtime>,
    stop: watch::Sender<bool>,
    reconnect: Arc<Notify>,
}

impl PushService {
    /// `session`: the app's eufy sign-in; `creds`: where the Google registration is kept (secret: encrypt it).
    pub fn start(session: Arc<dyn SessionStore>, creds: Arc<dyn SessionStore>, log: Log, handler: Arc<dyn PushHandler>) -> PushService {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("eufy-push").enable_all().build().expect("push runtime");
        let (stop, stop_rx) = watch::channel(false);
        let reconnect = Arc::new(Notify::new());
        let inner = Arc::new(Inner {
            cloud: EufyCloud::new(session, log.clone()),
            creds_store: creds,
            log,
            handler,
            devices: RwLock::new((HashMap::new(), 0)),
            recent: Mutex::new(HashMap::new()),
            saved: Mutex::new(None),
        });
        let r = reconnect.clone();
        rt.spawn(async move { inner.run(stop_rx, r).await });
        PushService { rt: Some(rt), stop, reconnect }
    }

    /// The network changed: the MCS socket went with the old one, so reconnect right away.
    pub fn reconnect_now(&self) { self.reconnect.notify_one(); }

    /// Forget the Google registration (sign-out; a new sign-in makes a new one).
    pub fn forget(creds: &dyn SessionStore) { creds.clear(); }

    pub fn stop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

impl Drop for PushService {
    fn drop(&mut self) { self.stop(); }
}

impl Inner {
    async fn run(self: Arc<Self>, mut stop: watch::Receiver<bool>, reconnect: Arc<Notify>) {
        let mut wait = Duration::from_secs(15);
        loop {
            self.handler.state(PushState::Connecting);
            let creds = match self.start_once().await {
                Ok(c) => {
                    wait = Duration::from_secs(15);
                    c
                }
                Err(e) => {
                    (self.log)(&format!("[push] start failed: {e}; retrying in {} s", wait.as_secs()));
                    self.handler.state(PushState::Failed(e));
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = stop.changed() => return,
                    }
                    wait = (wait * 2).min(Duration::from_secs(600));
                    continue;
                }
            };
            let ids = self.saved.lock().unwrap().as_ref().map(|s| s.1.clone()).unwrap_or_default();
            let (me1, me2, me3) = (self.clone(), self.clone(), self.clone());
            let c2 = creds.clone();
            let hooks = mcs::Hooks {
                log: self.log.clone(),
                on_ids: Box::new(move |ids| me1.save(&c2, ids)),
                on_connected: Box::new(move |on| me2.handler.state(if on { PushState::On } else { PushState::Connecting })),
                on_message: Box::new(move |d| me3.clone().on_message(d)),
            };
            match mcs::run(creds, ids, hooks, stop.clone(), reconnect.clone()).await {
                Ok(()) => return,
                Err(e) => {
                    // The registration is dead: start over with a new one.
                    (self.log)(&format!("[push] {e}: registering again"));
                    self.handler.state(PushState::Failed(e));
                    self.creds_store.clear();
                    *self.saved.lock().unwrap() = None;
                }
            }
        }
    }

    /// Registration (kept, or new), the token to eufy, the device list.
    async fn start_once(&self) -> Result<PushCreds, String> {
        if !self.cloud.logged_in() {
            return Err("not signed in".into());
        }
        let saved = self.load();
        let reg = fcm::FcmRegistrar::new(self.log.clone());
        let (creds, ids) = match saved {
            Some((c, ids)) if now_ms() - c.created_at < TOKEN_MAX_AGE_MS => (c, ids),
            Some((c, ids)) => match reg.refresh(&c).await {
                Ok(n) => (n, ids),
                Err(e) => {
                    (self.log)(&format!("[push] token refresh failed ({e}): registering again"));
                    (reg.register().await?, vec![])
                }
            },
            None => (reg.register().await?, vec![]),
        };
        self.save(&creds, &ids);
        // eufy wants the token on every start (the SDK does the same); harmless when it already has it.
        self.cloud.register_push_token(&creds.fcm_token).await.map_err(|e| e.msg)?;
        (self.log)("[push] token registered with eufy");
        if let Err(e) = self.refresh_devices().await {
            (self.log)(&format!("[push] device list: {e}"));
        }
        Ok(creds)
    }

    fn on_message(self: Arc<Self>, d: mcs::McsData) {
        let m = PushMessage { app_data: d.app_data, message_id: d.persistent_id, sent_ms: d.sent_ms };
        (self.log)(&format!("[push] message: {}", describe(&m)));
        let Some(e) = parse(&m) else {
            (self.log)(&format!("[push] message without an event (keys: {})", m.app_data.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ")));
            return;
        };
        let key = format!("{}:{:?}:{}", e.device_sn.as_deref().unwrap_or(""), e.code, e.unique_id.clone().unwrap_or_else(|| (e.sent_ms / 10_000).to_string()));
        let now = now_ms();
        {
            let mut r = self.recent.lock().unwrap();
            r.retain(|_, t| now - *t <= 30_000);
            if r.contains_key(&key) {
                return;
            }
            r.insert(key, now);
        }
        (self.log)(&format!("[push] event {} ({:?}) from …{}", e.kind, e.code, e.device_sn.as_deref().map(tail4).unwrap_or("?")));
        tokio::spawn(async move {
            let mut d = self.device(&e);
            if d.is_none() && now - self.devices.read().unwrap().1 > 60_000 {
                let _ = self.refresh_devices().await;
                d = self.device(&e);
            }
            if !self.handler.wanted(&e, d.as_ref()) {
                return;
            }
            // The picture (when wanted), when eufy sent one and it arrives quickly; otherwise the notification goes
            // out without it.
            let pic = if self.handler.wants_picture() {
                tokio::time::timeout(Duration::from_secs(6), self.picture(&e, d.as_ref())).await.ok().flatten()
            } else {
                None
            };
            self.handler.event(e, d, pic);
        });
    }

    fn device(&self, e: &PushEvent) -> Option<PushDevice> {
        let g = self.devices.read().unwrap();
        e.device_sn.as_ref().and_then(|s| g.0.get(s)).or_else(|| e.station_sn.as_ref().and_then(|s| g.0.get(s))).cloned()
    }

    async fn picture(&self, e: &PushEvent, d: Option<&PushDevice>) -> Option<Vec<u8>> {
        let url = e.picture_url.as_ref()?;
        let raw = self.cloud.download_media(url).await?;
        let did = {
            let g = self.devices.read().unwrap();
            let st = d.map(|d| d.station_sn.clone()).or_else(|| e.station_sn.clone()).unwrap_or_default();
            g.0.get(&st).and_then(|s| s.p2p_did.clone()).or_else(|| d.and_then(|d| d.p2p_did.clone()))
        };
        Some(decode_picture(&raw, did.as_deref()))
    }

    async fn refresh_devices(&self) -> Result<(), String> {
        let recs = self.cloud.device_records().await.map_err(|e| e.msg)?;
        let mut map = HashMap::new();
        for r in recs {
            let Some(sn) = j::s(r.get("device_sn")).filter(|s| !s.is_empty()) else { continue };
            let nonempty = |k: &str| j::s(r.get(k)).filter(|s| !s.is_empty());
            let name = nonempty("device_name").or_else(|| nonempty("device_alias_name")).unwrap_or_else(|| sn.clone());
            let station = nonempty("parent_sn").or_else(|| nonempty("station_sn")).unwrap_or_else(|| sn.clone());
            map.insert(sn.clone(), PushDevice { sn, name, station_sn: station, p2p_did: nonempty("p2p_did") });
        }
        *self.devices.write().unwrap() = (map, now_ms());
        Ok(())
    }

    fn load(&self) -> Option<(PushCreds, Vec<String>)> {
        let v: Value = j::parse(&self.creds_store.load()?)?;
        let c = PushCreds::from_json(v.get("creds")?)?;
        let ids = j::arr(v.get("persistentIds")).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        Some((c, ids))
    }

    fn save(&self, c: &PushCreds, ids: &[String]) {
        let ids: Vec<String> = ids.iter().rev().take(200).rev().cloned().collect();
        {
            let mut s = self.saved.lock().unwrap();
            if s.as_ref().map(|(sc, si)| sc == c && *si == ids).unwrap_or(false) {
                return;
            }
            *s = Some((c.clone(), ids.clone()));
        }
        self.creds_store.save(&j::json!({"creds": c.to_json(), "persistentIds": ids}).to_string());
    }
}
