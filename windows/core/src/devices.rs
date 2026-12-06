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

fn guess_kind(model: &str, parent: Option<&str>, sn: &str) -> DeviceKind {
    if model.starts_with("T8010") || model.starts_with("T8030") || model.starts_with("T8002") { DeviceKind::HomeBase }
    else if model.starts_with("T85") { DeviceKind::Lock }
    else if parent.map(|p| p != sn).unwrap_or(false) { DeviceKind::Camera }
    else { DeviceKind::Other }
}

pub(crate) fn to_info(raw: Value, params: BTreeMap<i32, String>) -> Option<DeviceInfo> {
    let sn = j::s(raw.get("device_sn"))?;
    let model = j::s(raw.get("device_model")).unwrap_or_default();
    let parent = j::s(raw.get("parent_sn")).filter(|p| !p.is_empty());
    let station = parent.clone().unwrap_or_else(|| sn.clone());
    let channel = j::i(raw.get("device_channel"));
    let kind = match properties::codec_of(&model) {
        Some("station") => DeviceKind::HomeBase,
        Some("camera") => DeviceKind::Camera,
        Some("lock") => DeviceKind::Lock,
        _ => guess_kind(&model, parent.as_deref(), &sn),
    };
    let mut caps: BTreeSet<String> = properties::specs_for(&model).map(|s| s.capabilities.iter().map(|c| c.to_string()).collect()).unwrap_or_default();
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
