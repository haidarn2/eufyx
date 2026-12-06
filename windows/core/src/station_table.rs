//! The station's own param table (Kotlin `StationTable.kt`): a `1103` (CAMERA_INFO) frame on channel 255 that a
//! HomeBase pushes on every P2P session once the level-2 key is up (answering `STATION_TABLE_QUERY`;
//! research/probes-2.md Q9):
//!
//! ```text
//! {params: [{dev_type, param_type, param_value}],                 // dev_type = the camera's channel; 255 = HomeBase
//!  db_bypass_str: [{channel, device_sn, param_type, param_value}], // param_value base64 (twice for 9269, 2730 …)
//!  main_sw_version, sec_sw_version, hb_bind_type, app_cloud_encrypt}
//! ```
//!
//! `params` values are plain text ("120", "196623", ""); `db_bypass_str` values are decoded here (base64, and once more
//! when the text is itself base64 of JSON). A bypass entry wins over a plain one for the same (channel, param).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::bytes::base64_lenient;
use crate::json as j;
use crate::p2p::{FrameListener, P2PFrame};
use crate::wire::cmd;

#[derive(Clone, Debug)]
pub(crate) struct StationTable {
    /// channel → param id → value as text.
    pub channels: HashMap<i32, BTreeMap<i32, String>>,
}

impl StationTable {
    pub fn of(&self, channel: i32) -> BTreeMap<i32, String> { self.channels.get(&channel).cloned().unwrap_or_default() }

    /// The table from a `1103` frame's JSON, or None when it isn't one (no `params` list).
    pub fn parse(v: &Value) -> Option<StationTable> {
        let params = j::arr(v.get("params"))?;
        let mut out: HashMap<i32, BTreeMap<i32, String>> = HashMap::new();
        for e in params {
            let (Some(ch), Some(ty)) = (j::i(e.get("dev_type")), j::i(e.get("param_type"))) else { continue };
            let Some(val) = text(e.get("param_value")) else { continue };
            out.entry(ch).or_default().insert(ty, val);
        }
        for e in j::arr(v.get("db_bypass_str")).map(|a| a.as_slice()).unwrap_or(&[]) {
            let (Some(ch), Some(ty)) = (j::i(e.get("channel")), j::i(e.get("param_type"))) else { continue };
            let Some(raw) = text(e.get("param_value")) else { continue };
            out.entry(ch).or_default().insert(ty, decode_bypass(&raw));
        }
        Some(StationTable { channels: out })
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => j::plain_text(Some(other)),
    }
}

fn is_b64(t: &str) -> bool { !t.is_empty() && t.len() % 4 == 0 && t.trim_end_matches('=').chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/') }

/// Base64 text → its plain text; again when that is base64 of JSON (9269, 2730 …). Left as is when not base64.
pub(crate) fn decode_bypass(raw: &str) -> String {
    let mut t = raw.trim().to_string();
    for round in 0..2 {
        if t.is_empty() || t.starts_with('{') || t.starts_with('[') { break; }
        if round == 1 && !is_b64(&t) { break; }
        let Some(bytes) = base64_lenient(&t) else { break };
        let Ok(dec) = String::from_utf8(bytes) else { break };
        if dec.is_empty() || dec.chars().any(|c| (c as u32) < 0x20 && !matches!(c, '\n' | '\r' | '\t')) { break; }
        // Only take the second round when it opens up JSON (a plain "1234" is valid base64 too).
        let d = dec.trim();
        if round == 1 && !(d.starts_with('{') || d.starts_with('[')) { break; }
        t = d.to_string();
    }
    t
}

/// The last param table each station sent (by station serial), with the values our own confirmed writes changed.
#[derive(Default)]
pub(crate) struct StationTables {
    tables: Mutex<HashMap<String, StationTable>>,
    /// Bumped on every table received, so a caller can wait for the next one.
    seq: Mutex<HashMap<String, tokio::sync::watch::Sender<u64>>>,
}

impl StationTables {
    pub fn get(&self, station_sn: &str) -> Option<StationTable> { self.tables.lock().unwrap().get(station_sn).cloned() }

    pub fn put(&self, station_sn: &str, t: StationTable) {
        self.tables.lock().unwrap().insert(station_sn.to_string(), t);
        let tx = self.seq.lock().unwrap().entry(station_sn.to_string()).or_insert_with(|| tokio::sync::watch::channel(0).0).clone();
        tx.send_modify(|n| *n += 1);
    }

    /// Note a value the station confirmed (shown until the next table arrives).
    pub fn update(&self, station_sn: &str, channel: i32, param: i32, value: &str) {
        if let Some(t) = self.tables.lock().unwrap().get_mut(station_sn) {
            t.channels.entry(channel).or_default().insert(param, value.to_string());
        }
    }

    /// Subscribe before asking for a table; `changed().await` then sees the next one.
    pub fn watch(&self, station_sn: &str) -> tokio::sync::watch::Receiver<u64> {
        self.seq.lock().unwrap().entry(station_sn.to_string()).or_insert_with(|| tokio::sync::watch::channel(0).0).subscribe()
    }

    /// A frame listener for a session to `station_sn`: keeps every `1103` table it carries.
    pub fn listener(self: &Arc<Self>, station_sn: &str) -> FrameListener {
        let (me, sn) = (Arc::downgrade(self), station_sn.to_string());
        Arc::new(move |f: &P2PFrame| {
            if f.command_id != cmd::CAMERA_INFO { return; }
            let (Some(me), Some(v)) = (me.upgrade(), f.json.as_ref()) else { return };
            if let Some(t) = StationTable::parse(v) { me.put(&sn, t); }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytes::b64;

    #[test]
    fn parses_a_synthetic_table() {
        let nested = b64(b64(br#"{"ai_detect_type":3,"ai_switch":1,"list":[]}"#).as_bytes());
        let v = j::json!({
            "params": [
                {"dev_type": 6, "param_type": 1249, "param_value": "60"},
                {"dev_type": 6, "param_type": 1298, "param_value": "196623"},
                {"dev_type": 6, "param_type": 1271, "param_value": ""},
                {"dev_type": 1, "param_type": 1249, "param_value": "120"},
                {"dev_type": 255, "param_type": 1176, "param_value": 3},
                {"dev_type": "x", "param_type": 1, "param_value": "skipped"}
            ],
            "db_bypass_str": [
                {"channel": 6, "device_sn": "T0000P0000000000", "param_type": 6257, "param_value": b64(b"1")},
                {"channel": 6, "device_sn": "T0000P0000000000", "param_type": 9269, "param_value": nested},
                {"channel": 6, "device_sn": "T0000P0000000000", "param_type": 6275, "param_value": b64(br#"[{"id":1}]"#)}
            ],
            "main_sw_version": "0.0.0.0"
        });
        let t = StationTable::parse(&v).unwrap();
        let s4 = t.of(6);
        assert_eq!(s4.get(&1249).map(String::as_str), Some("60"));
        assert_eq!(s4.get(&1298).map(String::as_str), Some("196623"));
        assert_eq!(s4.get(&1271).map(String::as_str), Some(""));
        assert_eq!(s4.get(&6257).map(String::as_str), Some("1"));
        assert_eq!(s4.get(&9269).map(String::as_str), Some(r#"{"ai_detect_type":3,"ai_switch":1,"list":[]}"#));
        assert_eq!(s4.get(&6275).map(String::as_str), Some(r#"[{"id":1}]"#));
        assert_eq!(t.of(1).get(&1249).map(String::as_str), Some("120"));
        assert_eq!(t.of(255).get(&1176).map(String::as_str), Some("3"));
        assert!(t.of(2).is_empty());
        assert!(StationTable::parse(&j::json!({"cmd": 1103})).is_none());
    }

    #[test]
    fn bypass_values_decode_once_unless_json() {
        // "MTIzNA==" is "1234", which is valid base64 itself: not decoded a second time.
        assert_eq!(decode_bypass(&b64(b"1234")), "1234");
        assert_eq!(decode_bypass("{\"a\":1}"), "{\"a\":1}");
        assert_eq!(decode_bypass(""), "");
    }

    #[test]
    fn tables_keep_confirmed_writes() {
        let tables = Arc::new(StationTables::default());
        let mut rx = tables.watch("HB");
        tables.put("HB", StationTable::parse(&j::json!({"params": [{"dev_type": 6, "param_type": 1249, "param_value": "60"}]})).unwrap());
        assert!(rx.has_changed().unwrap());
        rx.mark_unchanged();
        tables.update("HB", 6, 1249, "120");
        assert_eq!(tables.get("HB").unwrap().of(6).get(&1249).map(String::as_str), Some("120"));
        tables.update("other", 6, 1249, "120");
        assert!(tables.get("other").is_none());
    }
}
