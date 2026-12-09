//! What the backend keeps about each device (Kotlin `Devices.kt`): the public [`Device`] plus the wire facts P2P needs.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::sync::Arc;

use crate::api::{Device, DeviceKind, PropValue};
use crate::cloud::{CloudError, EufyCloud};
use crate::json as j;
use crate::{control, properties};

#[derive(Clone, Debug)]
pub(crate) struct DeviceInfo {
    pub device: Device,
    pub raw: Value,
    /// The station whose P2P session carries this device (its parent HomeBase, or itself).
    pub station_sn: String,
    pub channel: Option<i32>,
    pub p2p_did: Option<String>,
    /// `member.admin_user_id`: the account id P2P commands carry.
    pub admin_user_id: Option<String>,
    pub params: BTreeMap<i32, String>,
}

impl DeviceInfo {
    pub fn sn(&self) -> &str { &self.device.sn }
    pub fn model(&self) -> &str { &self.device.model }
    pub fn attached(&self) -> bool { self.station_sn != self.device.sn }
}

/// SDK `isPrivateIpv4`.
pub(crate) fn is_private_ipv4(s: &str) -> bool { s.parse::<Ipv4Addr>().map(|a| a.is_private()).unwrap_or(false) }

/// SDK `freshestLanIp`: the most recently updated private-IPv4 param, else `local_ip` / `ip_addr`.
pub(crate) fn freshest_lan_ip(raw: &Value) -> Option<String> {
    let mut best: Option<(String, i64)> = None;
    for p in j::arr(raw.get("params")).map(|v| v.as_slice()).unwrap_or(&[]) {
        let Some(v) = j::s(p.get("param_value")) else { continue };
        if !is_private_ipv4(&v) { continue; }
        let ts = j::l(p.get("update_time")).unwrap_or(0);
        if best.as_ref().map(|(_, b)| ts > *b).unwrap_or(true) { best = Some((v, ts)); }
    }
    if let Some((b, _)) = best { return Some(b); }
    for k in ["local_ip", "ip_addr"] {
        if let Some(v) = j::s(raw.get(k)) { if is_private_ipv4(&v) { return Some(v); } }
    }
    None
}

pub(crate) fn params_of(raw: &Value, into: &mut BTreeMap<i32, String>) {
    for p in j::arr(raw.get("params")).map(|v| v.as_slice()).unwrap_or(&[]) {
        let Some(pt) = j::i(p.get("param_type")) else { continue };
        let Some(v) = p.get("param_value") else { continue };
        if v.is_null() { continue; }
        into.insert(pt, j::s(Some(v)).unwrap_or_else(|| v.to_string()));
    }
}

/// SDK `codecFromModel` (security line): the family a model code belongs to, for a model the tables don't know.
/// Any other `T8…` code is a camera, the SDK's default for its security line.
pub(crate) fn codec_from_model(model: &str) -> Option<&'static str> {
    let m = model.trim().to_uppercase();
    let station = m.starts_with("T8N0") || m.starts_with("T9000") || ["T8010", "T8023", "T8025", "T8030"].iter().any(|p| m.starts_with(p))
        || (m.starts_with("T800") && m.as_bytes().get(4).map(u8::is_ascii_digit).unwrap_or(false));
    Some(if station { "station" }
    else if m.starts_with("T74") || m.starts_with("T85") { "lock" }
    else if m.starts_with("T8960") { "keypad" }
    else if m.starts_with("T89") { "sensor" }
    else if m.starts_with("T8L") { "light" }
    else if m.starts_with("T87A") { "display" }
    else if m.starts_with("T87B") { "tracker" }
    else if m.starts_with("T8") { "camera" }
    else { return None })
}

/// Params whose presence proves pan/tilt presets (SDK `PRESET_EVIDENCE_PARAMS`).
const PRESET_EVIDENCE: [i32; 5] = [1029, 6090, 6091, 6092, 6210];

/// What a model the tables don't know gets: its codec's baseline (SDK `codecBaseline`: a camera has live view,
/// snapshots and events), plus what its own params prove (pan/tilt presets, a battery), as the SDK's resolver grants
/// them.
pub(crate) fn fallback_capabilities(codec: Option<&str>, params: &BTreeMap<i32, String>) -> BTreeSet<String> {
    let base: &[&str] = match codec {
        Some("camera") => &["video", "snapshot", "motion", "person_detection", "camera"],
        Some("station") => &["arming", "storage"],
        Some("lock") => &["lock"],
        _ => &[],
    };
    let mut caps: BTreeSet<String> = base.iter().map(|c| c.to_string()).collect();
    if codec == Some("camera") {
        if PRESET_EVIDENCE.iter().any(|p| params.contains_key(p)) { caps.insert("ptz".into()); }
        if params.contains_key(&1101) { caps.insert("battery".into()); }
    }
    caps
}

pub(crate) fn to_info(raw: Value, params: BTreeMap<i32, String>) -> Option<DeviceInfo> {
    let sn = j::s(raw.get("device_sn"))?;
    let model = j::s(raw.get("device_model")).unwrap_or_default();
    let parent = j::s(raw.get("parent_sn")).filter(|p| !p.is_empty());
    let station = parent.clone().unwrap_or_else(|| sn.clone());
    let channel = j::i(raw.get("device_channel"));
    let specs = properties::specs_for(&model);
    let codec = specs.map(|s| s.codec).or_else(|| codec_from_model(&model));
    let kind = match codec {
        Some("station") => DeviceKind::HomeBase,
        Some("camera") => DeviceKind::Camera,
        Some("lock") => DeviceKind::Lock,
        // A sensor, keypad or other known non-camera family stays Other even when it hangs off a HomeBase.
        Some(_) => DeviceKind::Other,
        // A model code of no known family: a camera if it hangs off a HomeBase (what most of them are).
        None if parent.as_deref().map(|p| p != sn).unwrap_or(false) => DeviceKind::Camera,
        None => DeviceKind::Other,
    };
    let mut caps: BTreeSet<String> = match specs {
        Some(s) => s.capabilities.iter().map(|c| c.to_string()).collect(),
        None => fallback_capabilities(if kind == DeviceKind::Camera { Some("camera") } else { codec }, &params),
    };
    // "power": the card's on/off switch is offered (see control::power_wire).
    if kind == DeviceKind::Camera && control::power_wire(&model, station != sn, j::i(raw.get("device_type"))).is_some() { caps.insert("power".into()); }
    let name = j::s(raw.get("device_name")).filter(|n| !n.is_empty())
        .or_else(|| j::s(raw.get("device_alias_name")).filter(|n| !n.is_empty())).unwrap_or_else(|| sn.clone());
    let mut props = properties::resolve(&model, &params);
    // The house's clock (a POSIX rule): see home_time.
    match j::s(raw.get("time_zone")).filter(|t| !t.trim().is_empty()) {
        Some(tz) => { props.insert("timeZone".into(), PropValue::Str(tz)); }
        None => { props.insert("timeZone".into(), PropValue::Null); }
    }
    // A lock's raw state (param 6000: "4" locked, "3" unlocked): see Device::lock_state.
    if kind == DeviceKind::Lock {
        props.insert("lockState".into(), params.get(&6000).map(|v| PropValue::Str(v.clone())).unwrap_or(PropValue::Null));
    }
    let device = Device { sn: sn.clone(), name, model, kind, station_sn: Some(station.clone()), channel, capabilities: caps, props };
    Some(DeviceInfo {
        device,
        station_sn: station,
        channel,
        p2p_did: j::s(raw.get("p2p_did")).filter(|d| !d.is_empty()),
        admin_user_id: j::s(j::path(&raw, &["member", "admin_user_id"])).filter(|d| !d.is_empty()),
        params,
        raw,
    })
}

/// The account's devices: `get_devs_list` records, each overlaid with its live param list
/// (`devicemanage/get_device_param_list`; owner-gated, so a refusal just keeps the list's params).
pub(crate) async fn load(cloud: &Arc<EufyCloud>, overlay: bool) -> Result<Vec<DeviceInfo>, CloudError> {
    let recs = cloud.device_records().await?;
    let mut set = tokio::task::JoinSet::new();
    for (idx, raw) in recs.into_iter().enumerate() {
        let cloud = cloud.clone();
        set.spawn(async move {
            let mut params = BTreeMap::new();
            params_of(&raw, &mut params);
            if overlay {
                let sn = j::s(raw.get("device_sn")).unwrap_or_default();
                match cloud.post("devicemanage", "/app/devicemanage/get_device_param_list", &j::json!({"device_sns": [sn]})).await {
                    Ok(live) => {
                        let list = j::arr(live.get("params")).or_else(|| live.as_array()).cloned();
                        if let Some(list) = list { params_of(&j::json!({"params": list}), &mut params); }
                    }
                    Err(e) if e.expired => return Err(e),
                    Err(_) => {}
                }
            }
            Ok((idx, to_info(raw, params)))
        });
    }
    let mut out: Vec<(usize, DeviceInfo)> = Vec::new();
    while let Some(r) = set.join_next().await {
        match r {
            Ok(Ok((idx, Some(i)))) => out.push((idx, i)),
            Ok(Ok((_, None))) => {}
            Ok(Err(e)) => return Err(e),
            Err(e) => return Err(CloudError { msg: format!("device list task: {e}"), code: None, status: 0, expired: false }),
        }
    }
    out.sort_by_key(|(i, _)| *i);
    Ok(out.into_iter().map(|(_, i)| i).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(raw: Value, params: &[(i32, &str)]) -> DeviceInfo {
        to_info(raw, params.iter().map(|(k, v)| (*k, v.to_string())).collect()).unwrap()
    }

    #[test]
    fn the_accounts_models_keep_their_tables() {
        let s4 = info(j::json!({"device_sn": "T8172P0000000001", "device_model": "T8172", "parent_sn": "T8030P0000000001", "device_channel": 6}), &[]);
        assert_eq!(s4.device.kind, DeviceKind::Camera);
        assert!(s4.attached() && s4.device.has_ptz() && s4.device.dual_lens());
        let hb = info(j::json!({"device_sn": "T8030P0000000001", "device_model": "T8030", "p2p_did": "TEST-000000-ABCDE"}), &[]);
        assert_eq!(hb.device.kind, DeviceKind::HomeBase);
        let lock = info(j::json!({"device_sn": "T8506P0000000001", "device_model": "T8506", "parent_sn": "T8030P0000000001"}), &[]);
        assert_eq!(lock.device.kind, DeviceKind::Lock);
    }

    #[test]
    fn a_standalone_camera_is_its_own_station() {
        // An Indoor Cam S350 on its own: no parent, its own P2P id.
        let i = info(j::json!({"device_sn": "T8416P0000000001", "device_model": "T8416", "p2p_did": "TEST-000001-ABCDE", "device_channel": 0}), &[(1101, "90")]);
        assert_eq!(i.device.kind, DeviceKind::Camera);
        assert!(!i.attached());
        assert_eq!(i.station_sn, "T8416P0000000001");
        assert_eq!(i.device.station_sn.as_deref(), Some("T8416P0000000001"));
        assert_eq!(i.p2p_did.as_deref(), Some("TEST-000001-ABCDE"));
        assert!(i.device.has_ptz() && !i.device.dual_lens());
    }

    #[test]
    fn an_unknown_model_falls_back_to_its_family() {
        // A camera code the tables don't have: live view, snapshots and events at least, pan/tilt when its presets show.
        let cam = info(j::json!({"device_sn": "T84Z9P0000000001", "device_model": "T84Z9", "p2p_did": "TEST-000002-ABCDE"}), &[(6090, "[]"), (1101, "50")]);
        assert_eq!(cam.device.kind, DeviceKind::Camera);
        for c in ["video", "snapshot", "camera", "ptz", "battery"] { assert!(cam.device.capabilities.contains(c), "{c}"); }
        assert_eq!(cam.device.battery(), Some(50)); // the dictionary still names its params
        let fixed = info(j::json!({"device_sn": "T84Z8P0000000001", "device_model": "T84Z8", "parent_sn": "T8030P0000000001"}), &[]);
        assert!(fixed.device.capabilities.contains("video") && !fixed.device.has_ptz());
        // A HomeBase code the tables don't have, a sensor on a HomeBase, and a code of no known family (on one, alone).
        let hb = info(j::json!({"device_sn": "T8009P0000000001", "device_model": "T8009"}), &[]);
        assert_eq!(hb.device.kind, DeviceKind::HomeBase);
        assert!(hb.device.capabilities.contains("storage"));
        assert_eq!(info(j::json!({"device_sn": "T8900P0000000001", "device_model": "T8900", "parent_sn": "T8030P0000000001"}), &[]).device.kind, DeviceKind::Other);
        assert_eq!(info(j::json!({"device_sn": "X1P0000000001", "device_model": "X1", "parent_sn": "T8030P0000000001"}), &[]).device.kind, DeviceKind::Camera);
        assert_eq!(info(j::json!({"device_sn": "X1P0000000002", "device_model": "X1"}), &[]).device.kind, DeviceKind::Other);
    }

    #[test]
    fn model_families() {
        assert_eq!(codec_from_model("T8001"), Some("station"));
        assert_eq!(codec_from_model("T800A"), Some("camera"));
        assert_eq!(codec_from_model("t9000"), Some("station"));
        assert_eq!(codec_from_model("T85D0"), Some("lock"));
        assert_eq!(codec_from_model("T8960"), Some("keypad"));
        assert_eq!(codec_from_model("T8410"), Some("camera"));
        assert_eq!(codec_from_model("T2351"), None);
    }
}
