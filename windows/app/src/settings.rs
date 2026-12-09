//! Persistent settings: %APPDATA%\eufyX\settings.json (the Android app's `Settings`, as one JSON object). Read once at
//! start; each change is written in the background (latest wins), so the UI never waits on the disk.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;

use serde_json::{json, Map, Value};

pub struct Settings {
    v: Map<String, Value>,
    tx: mpsc::Sender<String>,
}

impl Settings {
    pub fn load() -> Settings {
        let path = crate::store::data_dir().join("settings.json");
        let v = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::Builder::new()
            .name("settings-writer".into())
            .spawn(move || writer(path, rx))
            .expect("settings thread");
        Settings { v, tx }
    }

    fn save(&self) {
        let _ = self.tx.send(Value::Object(self.v.clone()).to_string());
    }

    fn set(&mut self, k: &str, v: Value) {
        if self.v.get(k) == Some(&v) {
            return;
        }
        self.v.insert(k.to_string(), v);
        self.save();
    }

    fn map_get(&self, map: &str, k: &str) -> Option<&Value> { self.v.get(map).and_then(|m| m.get(k)) }

    fn map_set(&mut self, map: &str, k: &str, v: Value) {
        let m = self.v.entry(map.to_string()).or_insert_with(|| json!({}));
        if !m.is_object() {
            *m = json!({});
        }
        if m.get(k) == Some(&v) {
            return;
        }
        m.as_object_mut().unwrap().insert(k.to_string(), v);
        self.save();
    }

    fn str_list(&self, k: &str) -> Vec<String> {
        self.v.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
    }

    /// Start streams without sound (the default: a desktop app shouldn't surprise anyone with audio).
    pub fn muted(&self) -> bool { self.v.get("muted").and_then(Value::as_bool).unwrap_or(true) }
    pub fn set_muted(&mut self, v: bool) { self.set("muted", json!(v)) }

    /// "both" | "wide" | "ptz" | "pip" | "pipptz" for a dual-lens camera (`eufy_core::Lens` ids; PiP is live only).
    pub fn lens(&self, sn: &str) -> String { self.map_get("lens", sn).and_then(Value::as_str).unwrap_or("both").to_string() }
    pub fn set_lens(&mut self, sn: &str, v: &str) { self.map_set("lens", sn, json!(v)) }

    /// The PTZ zoom last set from here (the camera doesn't report it).
    pub fn ptz_zoom(&self, sn: &str) -> i32 { self.map_get("ptzZoom", sn).and_then(Value::as_i64).unwrap_or(1) as i32 }
    pub fn set_ptz_zoom(&mut self, sn: &str, v: i32) { self.map_set("ptzZoom", sn, json!(v)) }

    /// The PTZ lens is turned away from home, as far as this app knows (the camera can't be asked where it points).
    pub fn ptz_away(&self, sn: &str) -> bool { self.map_get("ptzAway", sn).and_then(Value::as_bool).unwrap_or(false) }
    pub fn set_ptz_away(&mut self, sn: &str, v: bool) { self.map_set("ptzAway", sn, json!(v)) }

    /// The player's list beside the picture (the clips, or a 24/7 camera's events) shown; E toggles it.
    pub fn side_open(&self) -> bool { self.v.get("sideOpen").and_then(Value::as_bool).unwrap_or(true) }
    pub fn set_side_open(&mut self, v: bool) { self.set("sideOpen", json!(v)) }

    pub fn playback_speed(&self) -> i32 { self.v.get("pbSpeed").and_then(Value::as_i64).unwrap_or(1) as i32 }
    pub fn set_playback_speed(&mut self, v: i32) { self.set("pbSpeed", json!(v)) }

    /// When a clip has played to its end: "next" | "loop" | "stop".
    pub fn clip_end(&self) -> String { self.v.get("clipEnd").and_then(Value::as_str).unwrap_or("next").to_string() }
    pub fn set_clip_end(&mut self, v: &str) { self.set("clipEnd", json!(v)) }

    /// Learned from the HomeBase: whether a camera has 24/7 footage, and when that was seen (epoch ms).
    pub fn continuous(&self, sn: &str) -> Option<(bool, i64)> {
        let s = self.map_get("cont", sn)?.as_str()?;
        let (a, b) = s.split_once(':').unwrap_or((s, "0"));
        Some((a == "1", b.parse().unwrap_or(0)))
    }
    pub fn set_continuous(&mut self, sn: &str, has: bool) {
        let v = format!("{}:{}", if has { 1 } else { 0 }, crate::util::now_ms());
        self.map_set("cont", sn, json!(v))
    }

    /// The aim crosshair's look.
    pub fn crosshair(&self) -> String { self.v.get("crosshairStyle").and_then(Value::as_str).unwrap_or("BRACKETS").to_string() }
    pub fn set_crosshair(&mut self, v: &str) { self.set("crosshairStyle", json!(v)) }

    /// The country picked at the last sign-in (never the email or password).
    pub fn sign_in_country(&self) -> Option<String> { self.v.get("signInCountry").and_then(Value::as_str).map(str::to_string) }
    pub fn set_sign_in_country(&mut self, v: &str) { self.set("signInCountry", json!(v)) }

    /// The home screen's camera order (serials), as arranged by dragging; empty = by name.
    pub fn camera_order(&self) -> Vec<String> { self.str_list("cameraOrder") }
    pub fn set_camera_order(&mut self, v: &[String]) { self.set("cameraOrder", json!(v)) }

    /// The "Other devices" order; empty = HomeBases first, then by kind and name.
    pub fn other_order(&self) -> Vec<String> { self.str_list("otherOrder") }
    pub fn set_other_order(&mut self, v: &[String]) { self.set("otherOrder", json!(v)) }

    /// The window's last size (logical pixels) and whether it was maximised.
    pub fn window(&self) -> Option<(f64, f64, bool)> {
        let w = self.v.get("window")?;
        Some((w.get("w")?.as_f64()?, w.get("h")?.as_f64()?, w.get("max").and_then(Value::as_bool).unwrap_or(false)))
    }
    pub fn set_window(&mut self, w: f64, h: f64, max: bool) { self.set("window", json!({"w": w.round(), "h": h.round(), "max": max})) }

    /// A PTZ setting last set from here (the camera doesn't report most of them): `key` is "tracking", "linkage",
    /// "speed", "autoCruise", "defaultAngle", "idle"; booleans are stored as 0/1.
    pub fn ptz_pref(&self, sn: &str, key: &str) -> Option<i64> { self.map_get(&format!("ptz.{key}"), sn).and_then(Value::as_i64) }
    pub fn set_ptz_pref(&mut self, sn: &str, key: &str, v: i64) { self.map_set(&format!("ptz.{key}"), sn, json!(v)) }

    /// The cameras picked for the live grid (serials); empty = the first ones that are on.
    pub fn grid_cameras(&self) -> Vec<String> { self.str_list("gridCameras") }
    pub fn set_grid_cameras(&mut self, v: &[String]) { self.set("gridCameras", json!(v)) }
    /// A camera's live picture shape (width / height) as the grid last saw it: its layout is right from the start.
    pub fn grid_shape(&self, sn: &str) -> Option<f32> { self.map_get("gridShapes", sn).and_then(Value::as_f64).map(|v| v as f32) }
    pub fn set_grid_shape(&mut self, sn: &str, a: f32) { self.map_set("gridShapes", sn, json!(a)) }
    /// The live grid's saved layout: its tiles in order ("SN" a camera, "SN:wide" / "SN:ptz" one lens of a dual-lens
    /// camera shown on its own); empty = the default.
    pub fn grid_layout(&self) -> Vec<String> { self.str_list("gridLayout") }
    pub fn set_grid_layout(&mut self, v: &[String]) { self.set("gridLayout", json!(v)) }
    /// The saved layout's tiles in the big block (where PTZ cameras go by default); empty = the default.
    pub fn grid_big(&self) -> Vec<String> { self.str_list("gridBig") }
    pub fn set_grid_big(&mut self, v: &[String]) { self.set("gridBig", json!(v)) }

    /// Event notifications (off until turned on, as on Android).
    pub fn notify_enabled(&self) -> bool { self.v.get("notify").and_then(Value::as_bool).unwrap_or(false) }
    pub fn set_notify_enabled(&mut self, v: bool) { self.set("notify", json!(v)) }

    /// Event kinds not notified about ("person", "ring", "vehicle", "pet", "package", "motion", "sound").
    pub fn notify_off_kinds(&self) -> Vec<String> { self.str_list("notifyOffKinds") }
    pub fn set_notify_off_kinds(&mut self, v: &[String]) { self.set("notifyOffKinds", json!(v)) }

    /// Cameras whose events don't notify (serials).
    pub fn notify_muted(&self) -> Vec<String> { self.str_list("notifyMuted") }
    pub fn set_notify_muted(&mut self, v: &[String]) { self.set("notifyMuted", json!(v)) }

    /// Look for a new release at start and twice a day (updates.rs).
    pub fn auto_update(&self) -> bool { self.v.get("autoUpdate").and_then(Value::as_bool).unwrap_or(true) }
    pub fn set_auto_update(&mut self, v: bool) { self.set("autoUpdate", json!(v)) }

    /// Notifications carry the event's picture (off: text only). On by default on a PC.
    pub fn notify_picture(&self) -> bool { self.v.get("notifyPicture").and_then(Value::as_bool).unwrap_or(true) }
    pub fn set_notify_picture(&mut self, v: bool) { self.set("notifyPicture", json!(v)) }

    /// Closing the window leaves the app running in the notification area (notifications keep coming).
    pub fn tray_on_close(&self) -> bool { self.v.get("trayOnClose").and_then(Value::as_bool).unwrap_or(true) }
    pub fn set_tray_on_close(&mut self, v: bool) { self.set("trayOnClose", json!(v)) }

    /// The one-time "still running in the tray" note was shown.
    pub fn tray_hint_shown(&self) -> bool { self.v.get("trayHintShown").and_then(Value::as_bool).unwrap_or(false) }
    pub fn set_tray_hint_shown(&mut self) { self.set("trayHintShown", json!(true)) }

    /// Start with Windows, hidden in the tray (the HKCU Run entry follows this).
    pub fn start_with_windows(&self) -> bool { self.v.get("startWithWindows").and_then(Value::as_bool).unwrap_or(false) }
    pub fn set_start_with_windows(&mut self, v: bool) { self.set("startWithWindows", json!(v)) }

    /// Lenses chosen per camera (for tests / diagnostics).
    #[allow(dead_code)]
    pub fn lenses(&self) -> HashMap<String, String> {
        self.v.get("lens").and_then(Value::as_object).map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default()
    }
}

fn writer(path: PathBuf, rx: mpsc::Receiver<String>) {
    while let Ok(mut text) = rx.recv() {
        // A burst of changes: only the last one needs writing.
        while let Ok(t) = rx.try_recv() {
            text = t;
        }
        let _ = crate::store::write_atomic(&path, text.as_bytes());
    }
}
