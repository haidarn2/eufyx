//! The home screen as it was last seen (Android's HomeCache): the device list and each card's latest picture, so the
//! home screen draws at once on launch while the cloud and the HomeBase answer. Plus event pictures (they never
//! change), the newest 500 kept, and the PTZ preset slots' pictures. All under %LOCALAPPDATA%\eufyX\cache.

use std::path::PathBuf;

use eufy_core::{Device, DeviceKind, PropValue};
use serde_json::{json, Map, Value};

use crate::store::write_atomic;

#[derive(Clone)]
pub struct Cache {
    devices: PathBuf,
    cards: PathBuf,
    events: PathBuf,
    presets: PathBuf,
}

fn kind_name(k: DeviceKind) -> &'static str {
    match k {
        DeviceKind::Camera => "CAMERA",
        DeviceKind::HomeBase => "HOMEBASE",
        DeviceKind::Lock => "LOCK",
        DeviceKind::Other => "OTHER",
    }
}

fn kind_of(s: &str) -> DeviceKind {
    match s {
        "CAMERA" => DeviceKind::Camera,
        "HOMEBASE" => DeviceKind::HomeBase,
        "LOCK" => DeviceKind::Lock,
        _ => DeviceKind::Other,
    }
}

/// A safe file name for a key (serials and event ids are plain, but never trust it).
fn safe(k: &str) -> String { k.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect() }

impl Cache {
    pub fn new() -> Cache {
        let root = crate::store::cache_dir();
        let cards = root.join("cards");
        let events = root.join("events");
        let presets = root.join("presets");
        let _ = std::fs::create_dir_all(&cards);
        let _ = std::fs::create_dir_all(&events);
        let _ = std::fs::create_dir_all(&presets);
        Cache { devices: root.join("home-devices.json"), cards, events, presets }
    }

    pub fn devices(&self) -> Option<Vec<Device>> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&self.devices).ok()?).ok()?;
        let list = v.as_array()?;
        Some(
            list.iter()
                .filter_map(|o| {
                    let props = o.get("props").and_then(Value::as_object).map(|p| {
                        p.iter()
                            .map(|(k, v)| {
                                let pv = match v {
                                    Value::Bool(b) => PropValue::Bool(*b),
                                    Value::Number(n) if n.is_i64() => PropValue::Int(n.as_i64().unwrap()),
                                    Value::Number(n) => PropValue::Float(n.as_f64().unwrap_or(0.0)),
                                    Value::String(s) => PropValue::Str(s.clone()),
                                    _ => PropValue::Null,
                                };
                                (k.clone(), pv)
                            })
                            .collect()
                    });
                    Some(Device {
                        sn: o.get("sn")?.as_str()?.to_string(),
                        name: o.get("name")?.as_str()?.to_string(),
                        model: o.get("model").and_then(Value::as_str).unwrap_or("").to_string(),
                        kind: kind_of(o.get("kind").and_then(Value::as_str).unwrap_or("")),
                        station_sn: o.get("stationSn").and_then(Value::as_str).map(str::to_string),
                        channel: o.get("channel").and_then(Value::as_i64).map(|c| c as i32),
                        capabilities: o.get("capabilities").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                        props: props.unwrap_or_default(),
                    })
                })
                .collect(),
        )
    }

    pub fn save_devices(&self, list: &[Device]) {
        let a: Vec<Value> = list
            .iter()
            .map(|d| {
                let mut props = Map::new();
                for (k, v) in &d.props {
                    let j = match v {
                        PropValue::Null => Value::Null,
                        PropValue::Bool(b) => json!(b),
                        PropValue::Int(i) => json!(i),
                        PropValue::Float(f) => json!(f),
                        PropValue::Str(s) => json!(s),
                    };
                    props.insert(k.clone(), j);
                }
                json!({
                    "sn": d.sn, "name": d.name, "model": d.model, "kind": kind_name(d.kind), "stationSn": d.station_sn,
                    "channel": d.channel, "capabilities": d.capabilities.iter().collect::<Vec<_>>(), "props": props,
                })
            })
            .collect();
        let _ = write_atomic(&self.devices, Value::Array(a).to_string().as_bytes());
    }

    /// (jpeg, taken_at) last shown for `sn`.
    pub fn picture(&self, sn: &str) -> Option<(Vec<u8>, Option<String>)> {
        let jpg = std::fs::read(self.cards.join(format!("{}.jpg", safe(sn)))).ok()?;
        let at = std::fs::read_to_string(self.cards.join(format!("{}.txt", safe(sn)))).ok().filter(|s| !s.is_empty());
        Some((jpg, at))
    }

    pub fn save_picture(&self, sn: &str, jpeg: &[u8], taken_at: Option<&str>) {
        let _ = write_atomic(&self.cards.join(format!("{}.jpg", safe(sn))), jpeg);
        let _ = write_atomic(&self.cards.join(format!("{}.txt", safe(sn))), taken_at.unwrap_or("").as_bytes());
    }

    pub fn event_picture(&self, key: &str) -> Option<Vec<u8>> { std::fs::read(self.events.join(format!("{}.jpg", safe(key)))).ok() }

    pub fn save_event_picture(&self, key: &str, jpeg: &[u8]) { let _ = write_atomic(&self.events.join(format!("{}.jpg", safe(key))), jpeg); }

    /// A PTZ preset slot's picture as last read from the camera (the pad's tiles show it at once next time).
    pub fn preset_picture(&self, sn: &str, slot: i32) -> Option<Vec<u8>> { std::fs::read(self.presets.join(format!("{}_{slot}.jpg", safe(sn)))).ok() }

    pub fn save_preset_picture(&self, sn: &str, slot: i32, jpeg: &[u8]) { let _ = write_atomic(&self.presets.join(format!("{}_{slot}.jpg", safe(sn))), jpeg); }

    /// The slot is empty now (deleted): its old picture mustn't come back.
    pub fn remove_preset_picture(&self, sn: &str, slot: i32) { let _ = std::fs::remove_file(self.presets.join(format!("{}_{slot}.jpg", safe(sn)))); }

    /// Keep the newest 500 event pictures.
    pub fn trim_event_pictures(&self) {
        let Ok(rd) = std::fs::read_dir(&self.events) else { return };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        files.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, p) in files.into_iter().skip(500) {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Signed out: nothing of the account stays.
    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.devices);
        for d in [&self.cards, &self.events, &self.presets] {
            if let Ok(rd) = std::fs::read_dir(d) {
                for e in rd.flatten() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}
