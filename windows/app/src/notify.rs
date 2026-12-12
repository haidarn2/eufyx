//! Event notifications (Android's push/Alerts.kt): the core's push receiver (Google's MCS connection, under this
//! app's own eufy sign-in) while they're on and signed in, and each event as a notification ([`crate::toast`]: a
//! Windows toast, or a macOS notification): the camera's name, what happened, the event's picture (unless text only is
//! chosen). A click brings the window back and opens the event in the player.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use eufy_core::push::{PushDevice, PushEvent, PushHandler, PushService, PushState};
use eufy_core::{Log, SessionStore};

use crate::settings::Settings;
use crate::store::{self, SealedStore};
use crate::toast::show as show_toast;

/// The event kinds the settings page lists: (setting key, label).
pub const KINDS: [(&str, &str); 7] = [
    ("person", "People"),
    ("ring", "Doorbell and alarms"),
    ("vehicle", "Vehicles"),
    ("pet", "Pets"),
    ("package", "Packages"),
    ("motion", "Motion"),
    ("sound", "Sound"),
];

/// A kind's settings group (strangers are people, crying is sound, the alarm goes with the doorbell).
pub fn kind_group(kind: &str) -> &str {
    match kind {
        "stranger" => "person",
        "crying" => "sound",
        "alarm" => "ring",
        k => k,
    }
}

#[derive(Default, Clone)]
struct Filter {
    off_kinds: Vec<String>,
    muted: Vec<String>,
    /// Show the event's picture (else text only).
    picture: bool,
}

struct Shared {
    state: Mutex<PushState>,
    filter: RwLock<Filter>,
    enabled: AtomicBool,
    ctx: egui::Context,
    log: Log,
}

struct Handler(Arc<Shared>);

impl PushHandler for Handler {
    fn state(&self, s: PushState) {
        *self.0.state.lock().unwrap() = s;
        self.0.ctx.request_repaint();
    }

    fn wanted(&self, e: &PushEvent, d: Option<&PushDevice>) -> bool {
        if !self.0.enabled.load(Ordering::Relaxed) {
            return false;
        }
        let f = self.0.filter.read().unwrap();
        let sn = e.device_sn.as_deref().or(d.map(|d| d.sn.as_str()));
        !f.off_kinds.iter().any(|k| k == kind_group(&e.kind)) && !sn.map(|s| f.muted.iter().any(|m| m == s)).unwrap_or(false)
    }

    fn wants_picture(&self) -> bool { self.0.filter.read().unwrap().picture }

    fn event(&self, e: PushEvent, d: Option<PushDevice>, picture: Option<Vec<u8>>) {
        let name = d.as_ref().map(|d| d.name.clone()).or(e.device_name.clone()).unwrap_or_else(|| "Camera".into());
        let sn = e.device_sn.clone().or(d.as_ref().map(|d| d.sn.clone()));
        let what = describe(&e);
        let launch = match &sn {
            Some(sn) => format!("ev|{sn}|{}", e.sent_ms / 1000),
            None => "show".into(),
        };
        let pic = picture.filter(|_| self.wants_picture()).and_then(|p| save_picture(&p));
        if let Err(err) = show_toast(&name, &what, e.sent_ms, pic.as_deref(), sn.as_deref(), &launch, sn.is_some()) {
            (self.0.log)(&format!("[push] toast failed: {err}"));
        }
    }
}

/// eufy's own phrasing ("Someone has been spotted").
fn describe(e: &PushEvent) -> String {
    let who = e.person_name.as_deref().map(str::trim).filter(|w| !w.is_empty() && (e.person_id.is_some() || e.code == Some(3111)));
    match e.kind.as_str() {
        "person" => match who {
            Some(w) if w.eq_ignore_ascii_case("stranger") => "A stranger has been spotted".into(),
            Some(w) => format!("{w} has been spotted"),
            None => "Someone has been spotted".into(),
        },
        "stranger" => "A stranger has been spotted".into(),
        "ring" => "Someone is ringing the doorbell".into(),
        "vehicle" => "A vehicle has been spotted".into(),
        "pet" => "A pet has been spotted".into(),
        "motion" => "Motion has been detected".into(),
        "sound" => "Sound has been detected".into(),
        "crying" => "Crying has been detected".into(),
        "package" => "Package activity".into(),
        "alarm" => "The alarm went off".into(),
        _ => e.body.clone().filter(|b| !b.trim().is_empty()).unwrap_or_else(|| "New event".into()),
    }
}

pub struct Alerts {
    shared: Arc<Shared>,
    service: Option<PushService>,
    creds: Arc<SealedStore>,
    signed_in: bool,
}

impl Alerts {
    pub fn new(ctx: &egui::Context, log: Log) -> Alerts {
        let shared = Arc::new(Shared { state: Mutex::new(PushState::Off), filter: RwLock::new(Filter::default()), enabled: AtomicBool::new(false), ctx: ctx.clone(), log });
        Alerts { shared, service: None, creds: Arc::new(SealedStore::new(store::data_dir().join("push.bin"))), signed_in: false }
    }

    /// Match the setting and the sign-in (called every frame: cheap). Signing out forgets the Google registration.
    pub fn sync(&mut self, signed_in: bool, s: &Settings, session: &Arc<SealedStore>) {
        if self.signed_in && !signed_in {
            self.service = None;
            PushService::forget(self.creds.as_ref());
        }
        self.signed_in = signed_in;
        let want = signed_in && s.notify_enabled();
        self.shared.enabled.store(want, Ordering::Relaxed);
        if want && self.service.is_none() {
            // (macOS asks the user once, now rather than at the first event.)
            #[cfg(target_os = "macos")]
            crate::toast::prepare();
            self.apply_filter(s);
            let session: Arc<dyn SessionStore> = session.clone();
            let creds: Arc<dyn SessionStore> = self.creds.clone();
            self.service = Some(PushService::start(session, creds, self.shared.log.clone(), Arc::new(Handler(self.shared.clone()))));
        } else if !want && self.service.is_some() {
            self.service = None;
        }
        if !want {
            *self.shared.state.lock().unwrap() = PushState::Off;
        }
    }

    /// The kinds and cameras to notify about, or the style, changed.
    pub fn apply_filter(&self, s: &Settings) {
        *self.shared.filter.write().unwrap() = Filter { off_kinds: s.notify_off_kinds(), muted: s.notify_muted(), picture: s.notify_picture() };
    }

    pub fn state(&self) -> PushState { self.shared.state.lock().unwrap().clone() }

    /// The network changed (or the PC woke up): reconnect to Google now.
    pub fn reconnect(&self) {
        if let Some(s) = &self.service {
            s.reconnect_now();
        }
    }

    pub fn shutdown(&mut self) { self.service = None; }

    /// A toast as an event would make it (the first camera, its last picture unless text only is chosen); a click
    /// opens its latest recording.
    pub fn test(&self, camera: Option<(&str, &str)>, picture: Option<Vec<u8>>) -> Result<(), String> {
        let (name, launch, sn) = match camera {
            Some((sn, name)) => (name.to_string(), format!("latest|{sn}"), Some(sn)),
            None => ("eufyX".to_string(), "show".to_string(), None),
        };
        let pic = picture.and_then(|p| save_picture(&p));
        show_toast(&name, "Someone has been spotted (a test notification)", crate::util::now_ms(), pic.as_deref(), sn, &launch, sn.is_some())
    }

    /// Said once, the first time closing the window leaves the app running.
    pub fn tray_hint(&self) {
        let where_ = if cfg!(target_os = "macos") { "the menu bar" } else { "the notification area" };
        let _ = show_toast("eufyX is still running", &format!("It keeps notifications coming from {where_}. Change this in Settings."), crate::util::now_ms(), None, None, "show", false);
    }
}

impl Drop for Alerts {
    fn drop(&mut self) { self.service = None; }
}

/// The picture in a file for the toast (%LOCALAPPDATA%\eufyX\toasts, or eufyX's Application Support folder on macOS;
/// the last 50 kept). JPEGs only.
fn save_picture(jpeg: &[u8]) -> Option<PathBuf> {
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let dir = store::local_dir().join("toasts");
    std::fs::create_dir_all(&dir).ok()?;
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let path = dir.join(format!("{}-{}.jpg", crate::util::now_ms(), SEQ.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&path, jpeg).ok()?;
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().map(|x| x == "jpg").unwrap_or(false)).collect();
        if files.len() > 50 {
            files.sort();
            for f in &files[..files.len() - 50] {
                let _ = std::fs::remove_file(f);
            }
        }
    }
    Some(path)
}

/// What a toast's click asks for.
pub enum Link {
    /// Bring the window back only.
    Show,
    /// An event: the camera and when (unix seconds).
    Event(String, i64),
    Live(String),
    /// The camera's latest recording.
    Latest(String),
}

pub fn parse_link(s: &str) -> Link {
    let p: Vec<&str> = s.split('|').collect();
    match p.as_slice() {
        ["ev", sn, at] if !sn.is_empty() => at.parse().map(|at| Link::Event(sn.to_string(), at)).unwrap_or(Link::Latest(sn.to_string())),
        ["live", sn] if !sn.is_empty() => Link::Live(sn.to_string()),
        ["latest", sn] if !sn.is_empty() => Link::Latest(sn.to_string()),
        _ => Link::Show,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        assert!(matches!(parse_link("ev|T8172P0000000001|1796744912"), Link::Event(s, 1796744912) if s == "T8172P0000000001"));
        assert!(matches!(parse_link("live|T1"), Link::Live(s) if s == "T1"));
        assert!(matches!(parse_link("latest|T1"), Link::Latest(_)));
        assert!(matches!(parse_link(""), Link::Show));
    }

    #[test]
    fn phrasing() {
        let e = PushEvent { kind: "person".into(), person_name: Some("Sam".into()), person_id: Some("3".into()), ..Default::default() };
        assert_eq!(describe(&e), "Sam has been spotted");
        let e = PushEvent { kind: "person".into(), person_name: Some("Sam".into()), ..Default::default() };
        assert_eq!(describe(&e), "Someone has been spotted");
        assert_eq!(kind_group("crying"), "sound");
    }
}
