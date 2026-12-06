//! What the HomeBase page shows, all read-only (Kotlin `StationInfo.kt`):
//!  - [`details`]: the station's cloud device record and params, with anything secret left out;
//!  - [`storage`]: its eMMC / hard drive usage, asked over P2P as the eufy app's HomeBase 3 plugin does: 1350 envelope
//!    `{cmd: 1307 APP_CMD_DISHMRG_NOTIFY, payload: {cmd: 11001 APP_CMD_DISKINFO, version: 0, mChannel: 255}}`,
//!    answered by a notify whose `body` holds `emmc_info` / `hdd_info` / `move_disk_info`.

use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::api::{Error, StationDetails, StationParam, StorageDisk, StorageInfo};
use crate::backend::Core;
use crate::devices::{freshest_lan_ip, DeviceInfo};
use crate::json as j;
use crate::p2p::P2PSession;
use crate::properties;
use crate::wire::cmd;

const DISHMRG_NOTIFY: i32 = 1307;
const DISKINFO: i32 = 11001;

/// Never shown, wherever they appear (param names, record keys, keys inside JSON values).
const SECRET: &[&str] = &["pwd", "passw", "secret", "token", "dsk", "wipn", "setup_code", "setup_id", "cipher", "private", "_key", "key_", "aes", "email", "phone"];
/// Record fields also left out: P2P ids and server lists, account details, signed URLs.
const RECORD_HIDDEN: &[&str] = &["avatar", "nick", "user_id", "cover_path", "url"];
const RECORD_HIDDEN_KEYS: &[&str] = &["params", "member", "p2p_conn", "app_conn", "permission"];

pub(crate) fn is_secret(key: &str) -> bool { let k = key.to_lowercase(); SECRET.iter().any(|s| k.contains(s)) }

fn hidden_in_record(key: &str) -> bool {
    let k = key.to_lowercase();
    is_secret(&k) || RECORD_HIDDEN_KEYS.contains(&k.as_str()) || k.ends_with("_did") || k.ends_with("did_list") || RECORD_HIDDEN.iter().any(|s| k.contains(s))
}

/// The same JSON with every secret-looking key's value masked.
pub(crate) fn redact(e: &Value) -> Value {
    match e {
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), if is_secret(k) { Value::String("•••".into()) } else { redact(v) })).collect()),
        Value::Array(a) => Value::Array(a.iter().map(redact).collect()),
        other => other.clone(),
    }
}

pub(crate) fn details(info: &DeviceInfo) -> StationDetails {
    let mut stamps = HashMap::new();
    for p in j::arr(info.raw.get("params")).map(|v| v.as_slice()).unwrap_or(&[]) {
        if let (Some(pt), Some(t)) = (j::i(p.get("param_type")), j::l(p.get("update_time")).filter(|t| *t > 0)) { stamps.insert(pt, t); }
    }
    let specs = properties::specs_for(info.model());
    let params = info.params.iter().filter_map(|(&id, raw)| {
        let def = properties::dictionary(id);
        let name = def.map(|d| d.name).or_else(|| specs.and_then(|s| s.by_param().get(&id)).map(|h| h.0.name));
        if name.map(is_secret).unwrap_or(false) { return None; }
        Some(StationParam { id, name: name.map(str::to_string), value: param_text(raw, def.and_then(|d| d.encoding)), updated_sec: stamps.get(&id).copied() })
    }).collect();
    let mut record = BTreeMap::new();
    if let Some(o) = info.raw.as_object() { flatten(o, "", &mut record); }
    StationDetails { sn: info.sn().to_string(), record, params, lan_ip: freshest_lan_ip(&info.raw) }
}

/// A param's text: JSON-encoded ones decoded (and their secrets masked).
pub(crate) fn param_text(raw: &str, encoding: Option<&str>) -> String {
    let t = raw.trim();
    let json = if encoding == Some("base64+json") {
        crate::bytes::b64_decode(t).and_then(|b| j::parse(&String::from_utf8_lossy(&b)))
    } else if encoding == Some("json") || t.starts_with('{') || t.starts_with('[') { j::parse(t) } else { None };
    match json { Some(v @ (Value::Object(_) | Value::Array(_))) => redact(&v).to_string(), _ => raw.to_string() }
}

fn flatten(o: &Map<String, Value>, prefix: &str, into: &mut BTreeMap<String, String>) {
    for (k, v) in o {
        if hidden_in_record(k) { continue; }
        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        match v {
            Value::Null => {}
            Value::Object(x) => flatten(x, &key, into),
            Value::Array(a) => if !a.is_empty() {
                let t = redact(v).to_string();
                into.insert(key, if t.chars().count() > 600 { format!("{}…", t.chars().take(600).collect::<String>()) } else { t });
            },
            p => if let Some(s) = j::s(Some(p)).filter(|s| !s.is_empty()) { into.insert(key, s); },
        }
    }
}

fn cache() -> &'static Mutex<HashMap<String, (Instant, StorageInfo)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, StorageInfo)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// The station's storage (read-only: 1307 with cmd 11001), cached 30 s unless `fresh`.
pub(crate) async fn storage(core: &Arc<Core>, sn: &str, fresh: bool) -> Result<StorageInfo, Error> {
    let info = core.info(sn).await?;
    let st = info.station_sn.clone();
    if !fresh { if let Some((at, s)) = cache().lock().unwrap().get(&st) { if at.elapsed() < Duration::from_secs(30) { return Ok(s.clone()); } } }
    let s = core.control_session(&st).await?;
    let body = core.db.queued(&st, async {
        if !s.has_level2_key() { s.await_level2(Duration::from_secs(8)).await; }
        let (_g, rx) = s.listen_once(|f| {
            if let Some(jv) = &f.json { return find_storage_body(jv, 0).map(Ok); }
            if f.command_id == cmd::SET_PAYLOAD && f.channel == 255 {
                if let Some(code) = P2PSession::result_code(f) { if code < 0 { return Some(Err(Error::Other(format!("the HomeBase refused the storage query ({code})")))); } }
            }
            None
        });
        let payload = j::json!({"cmd": DISKINFO, "version": 0, "mChannel": 255});
        if s.has_level2_key() {
            if !s.send_control_level2(DISHMRG_NOTIFY, 255, payload, 0) { return Err(Error::Other("not connected to the HomeBase".into())); }
        } else { s.send_set_payload_level1(DISHMRG_NOTIFY, payload, 255); }
        match tokio::time::timeout(Duration::from_secs(10), rx).await {
            Ok(Ok(r)) => r,
            _ => Err(Error::Timeout("the HomeBase didn't answer the storage query".into())),
        }
    }).await?;
    let out = parse_storage(&body, Some(info.model()));
    cache().lock().unwrap().insert(st, (Instant::now(), out.clone()));
    Ok(out)
}

const DISKS: [(&str, &str); 3] = [("emmc_info", "emmc"), ("hdd_info", "hdd"), ("move_disk_info", "removable")];

/// The object holding `emmc_info` / `hdd_info` / `move_disk_info`, wherever it sits in a notify (JSON strings opened).
pub(crate) fn find_storage_body(e: &Value, depth: u32) -> Option<Map<String, Value>> {
    if depth > 5 { return None; }
    match e {
        Value::Object(o) => if DISKS.iter().any(|(f, _)| o.contains_key(*f)) { Some(o.clone()) } else { o.values().find_map(|v| find_storage_body(v, depth + 1)) },
        Value::Array(a) => a.iter().find_map(|v| find_storage_body(v, depth + 1)),
        Value::String(s) => {
            let t = s.trim();
            if t.starts_with('{') && t.contains("_info") { j::parse(t).and_then(|v| find_storage_body(&v, depth + 1)) } else { None }
        }
        _ => None,
    }
}

/// Plugin `get_storage_info_parse_payload__v1`'s arithmetic, per disk.
pub(crate) fn parse_storage(body: &Map<String, Value>, model: Option<&str>) -> StorageInfo {
    let body_version = j::i(body.get("body_version")).unwrap_or(1);
    let mut disks = Vec::new();
    for (field, kind) in DISKS {
        let Some(d) = body.get(field).and_then(|v| v.as_object()) else { continue };
        let n = |k: &str| j::d(d.get(k));
        let Some(size) = n("disk_size").filter(|s| *s > 0.0) else { continue };
        let video = n("video_used").or(if kind == "removable" { n("disk_used") } else { None });
        let (total, free, system) = match kind {
            "emmc" => if body_version == 2 {
                (size, n("video_size").map(|v| v - n("video_used").unwrap_or(0.0)), n("video_size").map(|v| size - v))
            } else {
                let total = if model.map(|m| m.starts_with("T8030")).unwrap_or(false) && n("video_size").unwrap_or(0.0) > 0.0 { n("video_size").unwrap() } else { size };
                let system = 0.1 * total;
                (total, Some((total - system - n("video_used").unwrap_or(0.0)).max(0.0)), Some(system))
            },
            "hdd" => {
                let total = n("disk_size_1024").filter(|v| *v > 0.0).unwrap_or(size);
                let vs = n("video_size").unwrap_or(0.0);
                let sys = n("system_size").unwrap_or(0.0) + n("system_size_data").unwrap_or(0.0);
                let frac = if vs > 0.0 { 1.0 - (n("video_used").unwrap_or(0.0) + sys) / vs } else { 1.0 };
                (total, Some((total * frac).clamp(0.0, total)), (sys > 0.0).then_some(sys))
            }
            _ => (size, n("disk_used").map(|u| (size - u).max(0.0)), None),
        };
        let mut fields = BTreeMap::new();
        for (k, v) in d { if !is_secret(k) && !v.is_null() { fields.insert(k.clone(), j::s(Some(v)).unwrap_or_else(|| redact(v).to_string())); } }
        disks.push(StorageDisk {
            kind: kind.to_string(), total_mb: Some(total), video_mb: video, free_mb: free, system_mb: system,
            health: j::i(d.get("health")), work_status: j::i(d.get("work_status")), parted_status: j::i(d.get("parted_status")),
            model: j::s(d.get("device_module")).map(|m| m.trim().to_string()).filter(|m| !m.is_empty()), fields,
        });
    }
    let mut raw = BTreeMap::new();
    flatten_all(body, "", &mut raw);
    StorageInfo { disks, raw }
}

fn flatten_all(o: &Map<String, Value>, prefix: &str, into: &mut BTreeMap<String, String>) {
    for (k, v) in o {
        if is_secret(k) { continue; }
        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        match v {
            Value::Null => {}
            Value::Object(x) => flatten_all(x, &key, into),
            Value::Array(_) => { into.insert(key, redact(v).to_string()); }
            p => { into.insert(key, j::s(Some(p)).unwrap_or_else(|| p.to_string())); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_parse() {
        let body = j::json!({"hdd_info": {"disk_size": 1000.0, "video_size": 900.0, "video_used": 450.0, "system_size": 0.0, "health": 1}});
        let s = parse_storage(body.as_object().unwrap(), Some("T8030"));
        assert_eq!(s.disks.len(), 1);
        assert_eq!(s.disks[0].free_mb, Some(500.0));
        let nested = j::json!({"payload": {"body": "{\"emmc_info\": {\"disk_size\": 8}}"}});
        assert!(find_storage_body(&nested, 0).is_some());
        assert_eq!(redact(&j::json!({"dsk_key": "x", "a": 1}))["dsk_key"], "•••");
    }
}
