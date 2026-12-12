//! Everything the screens share (Android's AppModel.kt): the backend and sign-in, the device list, card pictures,
//! the events feed, the 24/7 probe, power and rename. Owned by the UI thread; background work reports back through
//! a channel ([`Msg`]), drained once per frame.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::NaiveDate;
use eufy_core::{AuthState, Auth, Backend, Device, DeviceKind, Error, Log, PropValue, RecordedEvent, SessionStore};
use egui::TextureHandle;

use crate::cache::Cache;
use crate::rt::{self, Job, Tx};
use crate::settings::Settings;
use crate::store::{self, SealedStore};
use crate::util::{self, now_ms, tail4};

/// eufy allows 2 phones + 1 tablet + 1 web portal per account; the phone app and the eufy-fix server are phones, the
/// Android app the tablet: this app signs in on the web-portal slot. (Not yet tried against eufy.)
const SIGN_IN_SLOT: &str = "WEB";

pub const EVENTS_MAX_DAYS: usize = 30;

pub struct CardPicture {
    pub tex: TextureHandle,
    pub taken_at: Option<String>,
}

#[derive(Default)]
pub struct HomeState {
    pub loading: bool,
    pub error: Option<String>,
    pub cameras: Vec<Device>,
    pub others: Vec<Device>,
    pub pictures: HashMap<String, CardPicture>,
    pub no_picture: HashSet<String>,
}

#[derive(Clone)]
pub struct EventsDay {
    pub day: NaiveDate,
    pub events: Option<Vec<RecordedEvent>>,
    pub error: Option<String>,
    pub loading: bool,
}

#[derive(Clone)]
pub struct EventsState {
    pub start: NaiveDate,
    pub days: Vec<EventsDay>,
    pub end: bool,
    pub generation: u64,
    pub follows_today: bool,
}

pub enum PicOutcome {
    Shown(CardPicture),
    Same,
    None,
    Failed,
}

pub enum Msg {
    Auth(AuthState),
    Devices { epoch: u64, res: Result<Vec<Device>, Error>, quiet: bool },
    DevicesQuiet { epoch: u64, list: Vec<Device> },
    Picture { epoch: u64, sn: String, outcome: PicOutcome },
    CachedPicture { sn: String, pic: CardPicture },
    EventsDay { gen: u64, day: NaiveDate, res: Result<Vec<RecordedEvent>, String> },
    /// `failed`: the read failed (not "the event has no picture"): worth another try later.
    EventPic { key: String, tex: Option<TextureHandle>, bytes: usize, failed: bool },
    Continuous { sn: String, has: bool },
    PowerDone { sn: String, err: Option<String> },
    RenameDone { sn: String, err: Option<String> },
    EventsTick,
    SignedOut,
}

struct EventPic {
    tex: TextureHandle,
    bytes: usize,
    used: u64,
}

pub struct Model {
    pub ctx: egui::Context,
    pub settings: Settings,
    pub backend: Arc<Backend>,
    epoch: u64,
    store: Arc<SealedStore>,
    remote_keys: Arc<SealedStore>,
    log: Log,
    auth: Arc<Auth>,
    pub auth_state: Option<AuthState>,
    pub home: HomeState,
    pub events: EventsState,
    /// Bumped whenever `events` changes (the Events page rebuilds its feed only then).
    pub events_version: u64,
    events_gen: u64,
    events_jobs: Vec<Job>,
    events_waiting: bool,
    pub events_watched: bool,
    events_at: i64,
    /// The Events page's camera filter (None = all).
    pub events_camera: Option<String>,
    /// Bumped to ask the Events page to scroll back to its top.
    pub events_scroll_top: u64,
    continuous: HashMap<String, bool>,
    pub power_pending: HashMap<String, bool>,
    /// When a camera's power switch last failed (the switch says so for a few seconds).
    pub power_failed: HashMap<String, Instant>,
    pub rename_result: Option<(String, Option<String>)>,
    event_pics: HashMap<String, EventPic>,
    event_pics_bytes: usize,
    event_pic_inflight: HashSet<String>,
    event_pic_seen: HashMap<String, Instant>,
    event_pic_missing: HashSet<String>,
    /// Pictures whose read failed (the HomeBase wasn't reachable): asked again after the next device refresh.
    event_pic_failed: HashSet<String>,
    use_counter: u64,
    picture_failed: HashSet<String>,
    pub cache: Cache,
    tx: Tx<Msg>,
    rx: Receiver<Msg>,
    refresh_job: Job,
    probe_job: Job,
    _tick_job: Job,
    /// A player is open (the 24/7 probe waits: range answers aren't tagged by camera).
    pub player_open: Arc<AtomicBool>,
    pub foreground: Arc<AtomicBool>,
    home_at: i64,
}

fn make_log() -> Log {
    if std::env::var("EUFYX_LOG").ok().as_deref() == Some("1") {
        let path = store::local_dir().join("log.txt");
        let file = std::sync::Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(path).ok());
        Arc::new(move |s: &str| {
            use std::io::Write;
            if let Some(f) = file.lock().unwrap().as_mut() {
                let t = chrono::Local::now().format("%H:%M:%S%.3f");
                let _ = writeln!(f, "{t} {s}");
            }
        })
    } else {
        Arc::new(|_: &str| {})
    }
}

impl Model {
    pub fn new(ctx: &egui::Context) -> Model {
        let store = Arc::new(store::session_store());
        store::import_session_if_asked(&store);
        let remote_keys = Arc::new(store::remote_key_store());
        let log = make_log();
        let backend = Arc::new(Backend::new(store.clone() as Arc<dyn SessionStore>, Some(remote_keys.clone() as Arc<dyn SessionStore>), log.clone()));
        let auth = Arc::new(Auth::new(store.clone(), log.clone()));
        auth.set_sign_in_model(SIGN_IN_SLOT);
        let (tx, rx) = rt::channel(ctx);
        let today = util::today();
        let mut m = Model {
            ctx: ctx.clone(),
            settings: Settings::load(),
            backend,
            epoch: 0,
            store,
            remote_keys,
            log,
            auth,
            auth_state: None,
            home: HomeState { loading: true, ..Default::default() },
            events: EventsState { start: today, days: vec![], end: false, generation: 0, follows_today: true },
            events_version: 0,
            events_gen: 0,
            events_jobs: vec![],
            events_waiting: false,
            events_watched: false,
            events_at: 0,
            events_camera: None,
            events_scroll_top: 0,
            continuous: HashMap::new(),
            power_pending: HashMap::new(),
            power_failed: HashMap::new(),
            rename_result: None,
            event_pics: HashMap::new(),
            event_pics_bytes: 0,
            event_pic_inflight: HashSet::new(),
            event_pic_seen: HashMap::new(),
            event_pic_missing: HashSet::new(),
            event_pic_failed: HashSet::new(),
            use_counter: 0,
            picture_failed: HashSet::new(),
            cache: Cache::new(),
            tx: tx.clone(),
            rx,
            refresh_job: Job::default(),
            probe_job: Job::default(),
            _tick_job: Job::default(),
            player_open: Arc::new(AtomicBool::new(false)),
            foreground: Arc::new(AtomicBool::new(true)),
            home_at: 0,
        };
        m.show_cached();
        m.start_auth();
        let t = tx.clone();
        m._tick_job.set(rt::spawn(async move {
            loop {
                rt::sleep_ms(120_000).await;
                t.send(Msg::EventsTick);
            }
        }));
        let c = m.cache.clone();
        rt::spawn(async move {
            rt::blocking(move || c.trim_event_pictures()).await;
        });
        m
    }

    pub fn log(&self, s: &str) { (self.log)(s) }

    /// The log itself (for the notifications' push receiver).
    pub fn log_fn(&self) -> Log { self.log.clone() }

    /// The signed-in session's store (shared with the push receiver: it registers under this sign-in).
    pub fn session_store(&self) -> Arc<SealedStore> { self.store.clone() }

    pub fn device(&self, sn: &str) -> Option<&Device> { self.home.cameras.iter().chain(self.home.others.iter()).find(|d| d.sn == sn) }

    // ---- sign-in --------------------------------------------------------------------------------------------

    fn start_auth(&mut self) {
        self.auth_state = Some(AuthState::Working);
        let (a, tx) = (self.auth.clone(), self.tx.clone());
        rt::spawn(async move {
            let st = a.resume().await;
            tx.send(Msg::Auth(st));
        });
    }

    fn on_auth(&mut self, st: AuthState) {
        let signed = matches!(st, AuthState::SignedIn { .. });
        self.auth_state = Some(st);
        if signed {
            // A resumed session is already in the backend made at start; only a fresh sign-in needs a new one.
            if !self.backend.logged_in() {
                self.new_backend();
            }
            self.refresh(false);
        }
    }

    fn new_backend(&mut self) {
        self.backend.close();
        self.backend = Arc::new(Backend::new(self.store.clone() as Arc<dyn SessionStore>, Some(self.remote_keys.clone() as Arc<dyn SessionStore>), self.log.clone()));
        self.epoch += 1;
    }

    pub fn auth_working(&self) -> bool { matches!(self.auth_state, Some(AuthState::Working)) }

    /// A fresh password sign-in (only ever from the user's own typing; the app never signs in by itself). Starts from a
    /// new Auth so nothing of an earlier attempt carries over. Only the country is remembered.
    pub fn sign_in(&mut self, email: String, password: String, country: String) {
        if self.auth_working() {
            return;
        }
        self.settings.set_sign_in_country(&country);
        let a = Arc::new(Auth::new(self.store.clone(), self.log.clone()));
        a.set_sign_in_model(SIGN_IN_SLOT);
        self.auth = a.clone();
        self.auth_step(async move { a.sign_in(&email, &password, &country).await });
    }

    pub fn captcha(&mut self, answer: String) {
        let a = self.auth.clone();
        self.auth_step(async move { a.captcha(&answer).await });
    }

    pub fn verify(&mut self, code: String) {
        let a = self.auth.clone();
        self.auth_step(async move { a.verify(&code).await });
    }

    pub fn restart_sign_in(&mut self) {
        if self.auth_working() || matches!(self.auth_state, Some(AuthState::SignedIn { .. })) {
            return;
        }
        let a = Arc::new(Auth::new(self.store.clone(), self.log.clone()));
        a.set_sign_in_model(SIGN_IN_SLOT);
        self.auth = a;
        self.auth_state = Some(AuthState::SignedOut);
    }

    fn auth_step(&mut self, f: impl std::future::Future<Output = AuthState> + Send + 'static) {
        self.auth_state = Some(AuthState::Working);
        let tx = self.tx.clone();
        rt::spawn(async move { tx.send(Msg::Auth(f.await)) });
    }

    pub fn sign_out(&mut self) {
        self.drop_session();
        self.auth_state = Some(AuthState::SignedOut);
    }

    fn session_expired(&mut self, why: &str) {
        self.log(&format!("[app] session rejected: {why}"));
        self.drop_session();
        self.auth_state = Some(AuthState::Failed("eufy signed this computer out. Sign in again.".into()));
    }

    fn drop_session(&mut self) {
        let a = self.auth.clone();
        rt::spawn(async move { a.sign_out().await });
        self.store.clear();
        self.remote_keys.clear();
        self.new_backend();
        self.picture_failed.clear();
        let c = self.cache.clone();
        rt::spawn(async move {
            rt::blocking(move || c.clear()).await;
        });
        self.clear_events();
        self.event_pics.clear();
        self.event_pics_bytes = 0;
        self.event_pic_missing.clear();
        self.event_pic_failed.clear();
        self.home_at = 0;
        self.home = HomeState::default();
    }

    // ---- the device list and pictures ---------------------------------------------------------------------

    /// Draw the home screen as last seen while the live data loads.
    fn show_cached(&mut self) {
        let Some(mut devices) = self.cache.devices() else { return };
        eufy_core::home_time::set_from(&devices);
        devices.sort_by_key(|d| d.name.to_lowercase());
        self.take_devices(devices);
        for d in self.home.cameras.clone() {
            let (c, tx, ctx) = (self.cache.clone(), self.tx.clone(), self.ctx.clone());
            rt::spawn(async move {
                let sn = d.sn.clone();
                let pic = rt::blocking(move || {
                    let (jpeg, at) = c.picture(&sn)?;
                    let img = crate::jpeg::decode(&jpeg, 960, crate::jpeg::Keep::Wide)?;
                    Some((img, at))
                })
                .await
                .flatten();
                if let Some((img, at)) = pic {
                    let tex = ctx.load_texture(format!("card-{}", d.sn), img, egui::TextureOptions::LINEAR);
                    tx.send(Msg::CachedPicture { sn: d.sn, pic: CardPicture { tex, taken_at: at } });
                }
            });
        }
    }

    fn take_devices(&mut self, sorted: Vec<Device>) {
        let (cams, others): (Vec<Device>, Vec<Device>) = sorted.into_iter().partition(|d| d.kind == DeviceKind::Camera);
        self.home.cameras = cams;
        self.home.others = others;
        let cams = self.home.cameras.clone();
        self.apply_continuous(&cams);
    }

    /// `quiet`: a background freshen: no spinner, and a failure keeps what's shown.
    pub fn refresh(&mut self, quiet: bool) {
        if !quiet {
            self.home.loading = true;
            self.home.error = None;
        }
        let (b, tx, epoch) = (self.backend.clone(), self.tx.clone(), self.epoch);
        self.refresh_job.set(rt::spawn(async move {
            let res = b.devices(true).await;
            tx.send(Msg::Devices { epoch, res, quiet });
        }));
    }

    fn on_devices(&mut self, res: Result<Vec<Device>, Error>, quiet: bool) {
        let mut devices = match res {
            Ok(d) => d,
            Err(Error::SessionExpired(m)) => {
                self.home.loading = false;
                self.session_expired(&m);
                return;
            }
            Err(Error::NotSignedIn) if !self.backend.logged_in() => {
                self.home.loading = false;
                return;
            }
            Err(e) => {
                self.home.loading = false;
                if !(quiet && !self.home.cameras.is_empty()) {
                    self.home.error = Some(e.to_string());
                }
                return;
            }
        };
        self.home_at = now_ms();
        self.home.loading = false;
        devices.sort_by_key(|d| d.name.to_lowercase());
        let c = self.cache.clone();
        let copy = devices.clone();
        rt::spawn(async move {
            rt::blocking(move || c.save_devices(&copy)).await;
        });
        self.take_devices(devices);
        let cams: Vec<String> = self.home.cameras.iter().map(|d| d.sn.clone()).collect();
        for sn in &cams {
            self.load_picture(sn, true);
        }
        let cams = self.home.cameras.clone();
        self.probe_continuous(&cams);
        // A failed picture read is tried again with each fresh list.
        self.event_pic_failed.clear();
        if std::mem::take(&mut self.events_waiting) {
            // The days put off until the cameras were known (still marked loading, so load_events would skip them).
            let gen = self.events.generation;
            let days: Vec<NaiveDate> = self.events.days.iter().filter(|d| d.loading).map(|d| d.day).collect();
            if days.is_empty() {
                self.load_events(None);
            }
            for d in days {
                self.fetch_events_day(gen, d);
            }
        } else if self.events_watched {
            self.load_events(None);
        }
        // Connect to the HomeBase ahead of the first click.
        let b = self.backend.clone();
        rt::spawn(async move {
            let _ = b.warm_up().await;
        });
    }

    fn update_devices(&mut self, mut list: Vec<Device>) {
        list.sort_by_key(|d| d.name.to_lowercase());
        let c = self.cache.clone();
        let copy = list.clone();
        rt::spawn(async move {
            rt::blocking(move || c.save_devices(&copy)).await;
        });
        self.take_devices(list);
    }

    pub fn load_picture(&mut self, sn: &str, retry: bool) {
        let shown = self.home.pictures.get(sn).and_then(|p| p.taken_at.clone());
        let (b, tx, epoch, c, ctx, sn) = (self.backend.clone(), self.tx.clone(), self.epoch, self.cache.clone(), self.ctx.clone(), sn.to_string());
        let fg = self.foreground.clone();
        rt::spawn(async move {
            let mut attempt = 0;
            let outcome = loop {
                match b.latest_picture(&sn).await {
                    Err(_) if retry && attempt == 0 => {
                        attempt += 1;
                        // One quick retry (a connection still coming up); after that, when the app comes back.
                        rt::sleep_ms(4_000).await;
                        if !fg.load(Ordering::Relaxed) {
                            break PicOutcome::Failed;
                        }
                    }
                    Err(_) => break PicOutcome::Failed,
                    Ok(None) => break PicOutcome::None,
                    Ok(Some(p)) => {
                        if p.taken_at.is_some() && p.taken_at == shown {
                            break PicOutcome::Same;
                        }
                        let (c2, sn2, jpeg, at) = (c.clone(), sn.clone(), p.jpeg, p.taken_at.clone());
                        let img = rt::blocking(move || {
                            c2.save_picture(&sn2, &jpeg, at.as_deref());
                            crate::jpeg::decode(&jpeg, 960, crate::jpeg::Keep::Wide)
                        })
                        .await
                        .flatten();
                        break match img {
                            Some(img) => PicOutcome::Shown(CardPicture { tex: ctx.load_texture(format!("card-{sn}"), img, egui::TextureOptions::LINEAR), taken_at: p.taken_at }),
                            None => PicOutcome::Failed,
                        };
                    }
                }
            };
            tx.send(Msg::Picture { epoch, sn, outcome });
        });
    }

    // ---- 24/7 -----------------------------------------------------------------------------------------------

    /// Whether a camera records 24/7 (false while unknown): its own setting where the cloud reports it, else learned.
    pub fn records_continuously(&self, sn: &str) -> bool { self.continuous.get(sn).copied().unwrap_or(false) }

    fn explicit_continuous(d: Option<&Device>) -> Option<bool> { d.and_then(|d| d.props.get("continuousRecording")).and_then(PropValue::as_bool) }

    /// Seen by a player: this camera has (or lacks) 24/7 footage. Its own setting, if reported, still wins.
    pub fn learn_continuous(&mut self, sn: &str, has: bool) {
        self.settings.set_continuous(sn, has);
        if Self::explicit_continuous(self.device(sn)).is_none() {
            self.continuous.insert(sn.to_string(), has);
        }
    }

    fn apply_continuous(&mut self, cams: &[Device]) {
        for d in cams {
            if let Some(v) = Self::explicit_continuous(Some(d)).or_else(|| self.settings.continuous(&d.sn).map(|c| c.0)) {
                self.continuous.insert(d.sn.clone(), v);
            }
        }
    }

    /// For cameras that don't report the setting: ask the HomeBase (read-only range query, one camera at a time) for
    /// the last two days' 24/7 footage, at most once a day per camera, after the cards' pictures.
    fn probe_continuous(&mut self, cams: &[Device]) {
        let todo: Vec<String> = cams
            .iter()
            .filter(|d| Self::explicit_continuous(Some(d)).is_none() && self.settings.continuous(&d.sn).map(|c| now_ms() - c.1 > 20 * 3600_000).unwrap_or(true))
            .map(|d| d.sn.clone())
            .collect();
        if todo.is_empty() {
            self.probe_job.cancel();
            return;
        }
        let (b, tx, open, fg) = (self.backend.clone(), self.tx.clone(), self.player_open.clone(), self.foreground.clone());
        self.probe_job.set(rt::spawn(async move {
            rt::sleep_ms(8_000).await;
            for sn in todo {
                while open.load(Ordering::Relaxed) || !fg.load(Ordering::Relaxed) {
                    rt::sleep_ms(5_000).await;
                }
                let now = util::now_sec();
                if let Ok(r) = b.continuous_ranges(&sn, now - 2 * 86400, now).await {
                    tx.send(Msg::Continuous { sn, has: !r.is_empty() });
                }
            }
        }));
    }

    // ---- power and rename (only ever from the user's own click) ------------------------------------------------

    pub fn set_power(&mut self, sn: &str, on: bool) {
        if self.power_pending.contains_key(sn) {
            return;
        }
        self.power_pending.insert(sn.to_string(), on);
        self.power_failed.remove(sn);
        let (b, tx, sn, epoch) = (self.backend.clone(), self.tx.clone(), sn.to_string(), self.epoch);
        rt::spawn(async move {
            let err = b.set_property(&sn, "enabled", PropValue::Bool(on)).await.err().map(|e| e.to_string());
            if err.is_none() {
                if let Ok(list) = b.devices(false).await {
                    tx.send(Msg::DevicesQuiet { epoch, list });
                }
            }
            let ok = err.is_none();
            tx.send(Msg::PowerDone { sn, err });
            // The HomeBase reports the change to the cloud in its own time: read the list again a little later.
            rt::sleep_ms(if ok { 6_000 } else { 3_000 }).await;
            if let Ok(list) = b.devices(true).await {
                tx.send(Msg::DevicesQuiet { epoch, list });
            }
        });
    }

    pub fn rename(&mut self, sn: &str, name: &str) {
        let (b, tx, sn, name, epoch) = (self.backend.clone(), self.tx.clone(), sn.to_string(), name.to_string(), self.epoch);
        self.rename_result = None;
        rt::spawn(async move {
            let err = b.rename_device(&sn, &name).await.err().map(|e| e.to_string());
            if err.is_none() {
                if let Ok(list) = b.devices(false).await {
                    tx.send(Msg::DevicesQuiet { epoch, list });
                }
            }
            tx.send(Msg::RenameDone { sn, err });
            rt::sleep_ms(5_000).await;
            if let Ok(list) = b.devices(true).await {
                tx.send(Msg::DevicesQuiet { epoch, list });
            }
        });
    }

    // ---- the events feed --------------------------------------------------------------------------------------

    /// `day` given: start the feed over at that day. None: freshen the top day in place, or start the feed, or move
    /// on to today after midnight.
    pub fn load_events(&mut self, day: Option<NaiveDate>) {
        let now = util::today();
        if day.is_none() && !self.events.days.is_empty() && !(self.events.follows_today && self.events.start != now) {
            let s = self.events.start;
            self.retry_events_day(s);
            return;
        }
        let d = day.unwrap_or(if self.events.follows_today { now } else { self.events.start }).min(now);
        self.events_jobs.clear();
        self.events_gen += 1;
        let gen = self.events_gen;
        self.events = EventsState { start: d, days: vec![EventsDay { day: d, events: None, error: None, loading: true }], end: false, generation: gen, follows_today: d == now };
        self.events_version += 1;
        self.events_scroll_top += 1;
        self.fetch_events_day(gen, d);
    }

    /// The next older day (one at a time; nothing while one loads, after one failed, or once the feed is full).
    pub fn load_older_events(&mut self) {
        let Some(last) = self.events.days.last() else { return };
        if self.events.end || self.events.days.iter().any(|d| d.loading) || last.events.is_none() {
            return;
        }
        self.events_version += 1;
        if self.events.days.len() >= EVENTS_MAX_DAYS {
            self.events.end = true;
            return;
        }
        let Some(d) = last.day.pred_opt() else { return };
        self.events.days.push(EventsDay { day: d, events: None, error: None, loading: true });
        let gen = self.events.generation;
        self.fetch_events_day(gen, d);
    }

    pub fn retry_events_day(&mut self, day: NaiveDate) {
        let Some(cur) = self.events.days.iter_mut().find(|d| d.day == day) else { return };
        if cur.loading {
            return;
        }
        cur.loading = true;
        cur.error = None;
        self.events_version += 1;
        let gen = self.events.generation;
        self.fetch_events_day(gen, day);
    }

    fn clear_events(&mut self) {
        self.events_jobs.clear();
        self.events_gen += 1;
        self.events = EventsState { start: util::today(), days: vec![], end: false, generation: self.events_gen, follows_today: true };
        self.events_version += 1;
    }

    fn fetch_events_day(&mut self, gen: u64, d: NaiveDate) {
        if self.home.cameras.is_empty() && self.home.loading {
            // Right after launch the device list may still be on its way: fetched when it lands.
            self.events_waiting = true;
            return;
        }
        let cams: Vec<String> = self.home.cameras.iter().map(|c| c.sn.clone()).collect();
        let (b, tx) = (self.backend.clone(), self.tx.clone());
        let mut job = Job::default();
        job.set(rt::spawn(async move {
            let day = util::day_string(d);
            let handles: Vec<_> = cams
                .iter()
                .map(|sn| {
                    let (b, sn, day) = (b.clone(), sn.clone(), day.clone());
                    rt::rt().spawn(async move { b.events(&sn, &day, false).await })
                })
                .collect();
            let mut ok = Vec::new();
            let mut failed: Option<String> = None;
            let mut any_ok = false;
            for h in handles {
                match h.await {
                    Ok(Ok(v)) => {
                        any_ok = true;
                        ok.extend(v);
                    }
                    Ok(Err(e)) => failed = failed.or(Some(e.to_string())),
                    Err(e) => failed = failed.or(Some(e.to_string())),
                }
            }
            let res = if !any_ok && failed.is_some() { Err(failed.unwrap()) } else { Ok(ok) };
            tx.send(Msg::EventsDay { gen, day: d, res });
        }));
        self.events_jobs.retain(Job::active);
        self.events_jobs.push(job);
    }

    fn on_events_day(&mut self, gen: u64, d: NaiveDate, res: Result<Vec<RecordedEvent>, String>) {
        if self.events.generation != gen {
            return;
        }
        self.events_version += 1;
        match res {
            Err(e) => {
                self.log(&format!("[app] events for {d} failed: {e}"));
                if let Some(x) = self.events.days.iter_mut().find(|x| x.day == d) {
                    x.loading = false;
                    x.error = Some(e);
                }
            }
            Ok(mut list) => {
                let mut seen = HashSet::new();
                list.retain(|e| seen.insert(format!("{}{}", e.sn, e.id)));
                list.sort_by(|a, b| b.start.cmp(&a.start));
                if d == self.events.start {
                    self.events_at = now_ms();
                }
                // An event must not show under two days.
                let elsewhere: HashSet<String> =
                    self.events.days.iter().filter(|o| o.day != d).flat_map(|o| o.events.iter().flatten().map(|e| format!("{}{}", e.sn, e.id))).collect();
                if !elsewhere.is_empty() {
                    list.retain(|e| !elsewhere.contains(&format!("{}{}", e.sn, e.id)));
                }
                if let Some(x) = self.events.days.iter_mut().find(|x| x.day == d) {
                    x.events = Some(list);
                    x.loading = false;
                    x.error = None;
                }
            }
        }
    }

    /// An event's picture at list size: memory, else (once the row has been on screen 150 ms) disk or the HomeBase.
    pub fn event_picture(&mut self, e: &RecordedEvent) -> Option<egui::TextureId> {
        let key = format!("{}_{}", e.sn, e.id);
        self.use_counter += 1;
        if let Some(p) = self.event_pics.get_mut(&key) {
            p.used = self.use_counter;
            return Some(p.tex.id());
        }
        if self.event_pic_inflight.contains(&key) || self.event_pic_missing.contains(&key) || self.event_pic_failed.contains(&key) {
            return None;
        }
        let now = Instant::now();
        let first = *self.event_pic_seen.entry(key.clone()).or_insert(now);
        if now.duration_since(first) < Duration::from_millis(150) {
            self.ctx.request_repaint_after(Duration::from_millis(160));
            return None;
        }
        self.event_pic_inflight.insert(key.clone());
        let (b, tx, c, ctx, sn, id) = (self.backend.clone(), self.tx.clone(), self.cache.clone(), self.ctx.clone(), e.sn.clone(), e.id.clone());
        rt::spawn(async move {
            let k2 = key.clone();
            let c2 = c.clone();
            let mut jpeg = rt::blocking(move || c2.event_picture(&k2)).await.flatten();
            let mut failed = false;
            if jpeg.is_none() {
                match b.event_picture(&sn, &id).await {
                    Ok(Some(p)) => {
                        let (c3, k3, bytes) = (c.clone(), key.clone(), p.jpeg.clone());
                        rt::blocking(move || c3.save_event_picture(&k3, &bytes)).await;
                        jpeg = Some(p.jpeg);
                    }
                    Ok(None) => {}
                    Err(_) => failed = true,
                }
            }
            let img = match jpeg {
                Some(j) => rt::blocking(move || crate::jpeg::decode(&j, 480, crate::jpeg::Keep::Ptz)).await.flatten(),
                None => None,
            };
            let bytes = img.as_ref().map(|i| i.width() * i.height() * 4).unwrap_or(0);
            let tex = img.map(|i| ctx.load_texture(format!("ev-{key}"), i, egui::TextureOptions::LINEAR));
            tx.send(Msg::EventPic { key, tex, bytes, failed });
        });
        None
    }

    pub fn has_tried_event_picture(&self, e: &RecordedEvent) -> bool { self.event_pic_missing.contains(&format!("{}_{}", e.sn, e.id)) }

    // ---- app lifecycle ----------------------------------------------------------------------------------------

    /// Minimised for a while: let go of the HomeBase connections.
    pub fn on_background(&mut self) {
        if !self.foreground.swap(false, Ordering::Relaxed) {
            return;
        }
        self.backend.pause();
    }

    /// Back in front: reconnect early, retry pictures that failed, freshen a stale list.
    pub fn on_foreground(&mut self) {
        if self.foreground.swap(true, Ordering::Relaxed) {
            return;
        }
        self.backend.resume();
        if !matches!(self.auth_state, Some(AuthState::SignedIn { .. })) {
            return;
        }
        if self.home_at > 0 && now_ms() - self.home_at > 5 * 60_000 {
            self.refresh(true);
        } else {
            for sn in self.picture_failed.clone() {
                self.load_picture(&sn, false);
            }
        }
        if self.events_watched && now_ms() - self.events_at > 60_000 {
            self.load_events(None);
        }
    }

    /// Drain the background results (once per frame).
    pub fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Auth(st) => self.on_auth(st),
                Msg::Devices { epoch, res, quiet } => {
                    if epoch == self.epoch {
                        self.on_devices(res, quiet)
                    }
                }
                Msg::DevicesQuiet { epoch, list } => {
                    if epoch == self.epoch {
                        self.update_devices(list)
                    }
                }
                Msg::Picture { epoch, sn, outcome } => {
                    if epoch != self.epoch {
                        continue;
                    }
                    match outcome {
                        PicOutcome::Shown(p) => {
                            self.picture_failed.remove(&sn);
                            self.home.no_picture.remove(&sn);
                            self.home.pictures.insert(sn, p);
                        }
                        PicOutcome::Same => {
                            self.picture_failed.remove(&sn);
                        }
                        PicOutcome::None => {
                            self.picture_failed.remove(&sn);
                            self.home.no_picture.insert(sn);
                        }
                        PicOutcome::Failed => {
                            self.log(&format!("[app] picture for …{} failed", tail4(&sn)));
                            self.picture_failed.insert(sn);
                        }
                    }
                }
                Msg::CachedPicture { sn, pic } => {
                    self.home.pictures.entry(sn).or_insert(pic);
                }
                Msg::EventsDay { gen, day, res } => self.on_events_day(gen, day, res),
                Msg::EventPic { key, tex, bytes, failed } => {
                    self.event_pic_inflight.remove(&key);
                    match tex {
                        Some(tex) => {
                            self.use_counter += 1;
                            self.event_pics_bytes += bytes;
                            self.event_pics.insert(key, EventPic { tex, bytes, used: self.use_counter });
                            // Keep ~24 MB of decoded event pictures; drop the least recently drawn.
                            while self.event_pics_bytes > 24 * 1024 * 1024 && self.event_pics.len() > 1 {
                                let oldest = self.event_pics.iter().min_by_key(|(_, p)| p.used).map(|(k, _)| k.clone()).unwrap();
                                if let Some(p) = self.event_pics.remove(&oldest) {
                                    self.event_pics_bytes -= p.bytes;
                                }
                            }
                        }
                        None if failed => {
                            self.event_pic_failed.insert(key);
                        }
                        None => {
                            self.event_pic_missing.insert(key);
                        }
                    }
                }
                Msg::Continuous { sn, has } => self.learn_continuous(&sn, has),
                Msg::PowerDone { sn, err } => {
                    self.power_pending.remove(&sn);
                    if let Some(e) = err {
                        self.log(&format!("[app] switching …{} failed: {e}", tail4(&sn)));
                        self.power_failed.insert(sn, Instant::now());
                    }
                }
                Msg::RenameDone { sn, err } => self.rename_result = Some((sn, err)),
                Msg::EventsTick => {
                    let today = util::today();
                    if self.foreground.load(Ordering::Relaxed) && self.events_watched && (self.events.start == today || self.events.follows_today) {
                        self.load_events(None);
                    }
                }
                Msg::SignedOut => {}
            }
        }
        if self.event_pic_seen.len() > 400 {
            let now = Instant::now();
            self.event_pic_seen.retain(|_, t| now.duration_since(*t) < Duration::from_secs(5));
        }
    }

    pub fn close(&self) { self.backend.close(); }
}
