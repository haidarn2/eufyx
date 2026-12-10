//! The camera page's settings, notification switches, snooze, activity zones and the S4's Wi-Fi signal test (Kotlin
//! `DeviceSettings.kt`; research/eufy-app-features.md 2.4, 3.6, 3.7; probes-2.md Q8, Q9; research/activity-zones.md).
//! What each model offers and how it's written is in [`crate::device_specs`] and [`crate::zone_specs`].
//!
//! Values are read from the HomeBase's param table ([`crate::station_table`], pushed on every session), over eufy's
//! cloud copy of the device's params. A write sends the plugin's frame, waits for the station's answer, and notes the
//! new value in the held table; the backend then uploads the plugin's `update` param to the cloud (when
//! `store_settings_in_cloud` is on), like the night vision write. A frame the station doesn't answer counts as done
//! only when a fresh table from the station shows the new value.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::api::{ActivityZones, Error, ZoneList};
use crate::backend::Core;
use crate::bytes::{i32le, tail4};
use crate::cloud::CloudParam;
use crate::device_specs::{self as specs, CameraSettings, Ctx, Plan, Snooze, Wire};
use crate::json as j;
use crate::p2p::{P2PFrame, P2PSession, STATION_TABLE_QUERY};
use crate::station_table::StationTable;
use crate::wire::{self, cmd};
use crate::zone_specs;

// ---- reading ----------------------------------------------------------------------------------------------------

/// The table for `sn`'s station, waiting for one when none came yet; `fresh` asks the station for a new one (the
/// SDK's own read-only table query, as sent at every session start).
async fn table(core: &Arc<Core>, sn: &str, station_sn: &str, fresh: bool) -> Option<StationTable> {
    let tables = core.stations.tables.clone();
    if !fresh {
        if let Some(t) = tables.get(station_sn) { return Some(t); }
    }
    let mut rx = tables.watch(station_sn);
    rx.mark_unchanged();
    let s = core.control_session(sn).await.ok()?;
    if !s.has_level2_key() { s.await_level2(Duration::from_secs(8)).await; }
    if !fresh {
        if let Some(t) = tables.get(station_sn) { return Some(t); }
    } else {
        s.send_raw_level2(&STATION_TABLE_QUERY, 0, cmd::CAMERA_INFO, 8, 0);
    }
    let _ = tokio::time::timeout(Duration::from_secs(6), rx.changed()).await;
    tables.get(station_sn)
}

/// The camera's current params (the station table's entries for its channel over the cloud copy), and whether the
/// station table had any.
async fn params(core: &Arc<Core>, sn: &str, fresh: bool) -> Result<(BTreeMap<i32, String>, bool), Error> {
    let i = core.info(sn).await?;
    let mut p = i.params.clone();
    let mut own = false;
    if let (true, Some(ch)) = (i.attached(), i.channel) {
        if let Some(t) = table(core, sn, &i.station_sn, fresh).await {
            let o = t.of(ch);
            own = !o.is_empty();
            p.extend(o);
        } else {
            (core.log)(&format!("[settings {}] no station table: using the cloud copy", tail4(sn)));
        }
    }
    Ok((p, own))
}

fn now_sec() -> i64 { chrono::Utc::now().timestamp() }

pub(crate) async fn read(core: &Arc<Core>, sn: &str, fresh: bool) -> Result<Option<CameraSettings>, Error> {
    let i = core.info(sn).await?;
    if specs::family(i.model()).is_none() || !i.attached() { return Ok(None); }
    let (p, from_station) = params(core, sn, fresh).await?;
    Ok(Some(CameraSettings {
        settings: specs::settings(i.model(), &p),
        snooze: specs::snooze_of(p.get(&specs::SNOOZE).map(String::as_str), now_sec()),
        can_snooze: specs::can_snooze(i.model()),
        signal_test: specs::family(i.model()) == Some(specs::S4),
        from_station,
    }))
}

// ---- writing ----------------------------------------------------------------------------------------------------

async fn ctx(core: &Arc<Core>, sn: &str) -> Result<Ctx, Error> {
    let i = core.info(sn).await?;
    let ch = core.camera_channel(sn).await?;
    // The current params too: a write that rewrites a stored JSON (the S4's 2730) keeps the rest of it.
    let params = params(core, sn, false).await.map(|p| p.0).unwrap_or_default();
    Ok(Ctx { model: i.model().to_string(), channel: ch as i32, now_sec: now_sec(), params, account: i.admin_user_id.clone() })
}

/// The result code in a station's answer frame: 4 bytes, or padded to 132 (as for 1035 / 1350 / 1700).
fn code(f: &P2PFrame) -> Option<i32> { (f.json.is_none() && (f.data.len() == 4 || f.data.len() == 132)).then(|| i32le(&f.data, 0)) }

/// Send one frame and wait for the station's result for (command, channel): Some(0) = done; one retry on codes 1–20
/// (SDK `WRITE_ANSWER`). None: no answer within `timeout`.
async fn answered(s: &Arc<P2PSession>, command_id: u16, channel: u8, timeout: Duration, send: impl Fn() -> bool) -> Result<Option<i32>, Error> {
    for attempt in 0..2 {
        let (_g, rx) = s.listen_once(move |f| if f.command_id == command_id && f.channel == channel { code(f) } else { None });
        if !send() { return Err(Error::Other(format!("command {command_id} not sent (the HomeBase session isn't ready)"))); }
        let c = match tokio::time::timeout(timeout, rx).await { Ok(Ok(c)) => c, _ => return Ok(None) };
        if c == 0 { return Ok(Some(0)); }
        if attempt == 0 && (1..=20).contains(&c) { continue; }
        return Ok(Some(c));
    }
    Ok(None)
}

/// Send a planned write, frame by frame; then note it in the held table.
async fn run(core: &Arc<Core>, sn: &str, plan: &Plan, what: &str) -> Result<(), Error> {
    let s = core.control_session(sn).await?;
    if !s.has_level2_key() && !s.await_level2(Duration::from_secs(8)).await {
        return Err(Error::Other("the HomeBase session isn't ready (no level-2 key)".into()));
    }
    let t10 = Duration::from_secs(10);
    for w in &plan.wires {
        let code = match w {
            Wire::Payload { cmd: c, payload, channel, m_value3 } => {
                let ch = *channel as u8;
                answered(&s, cmd::SET_PAYLOAD, ch, t10, || s.send_control_level2(*c, ch, payload.clone(), *m_value3)).await?
            }
            Wire::Control { command_type, data, channel } => {
                let ch = *channel as u8;
                let json = j::json!({"commandType": command_type, "data": data}).to_string();
                answered(&s, cmd::CONTROL_PAYLOAD, ch, t10, || s.send_raw_level2(json.as_bytes(), ch, cmd::CONTROL_PAYLOAD, 8, 0)).await?
            }
            Wire::Direct { cmd: c, value, channel } => {
                let ch = *channel as u8;
                let body = wire::direct_binary_body(*value, &s.admin_user_id, Some(*channel)).ok_or_else(|| Error::Other("no account id".into()))?;
                answered(&s, *c, ch, t10, || s.send_raw_level2(&body, ch, *c, 8, 0)).await?
            }
            Wire::Json { cmd: c, fields, channel, account_key } => {
                let ch = *channel as u8;
                let mut o = serde_json::Map::new();
                o.insert((*account_key).into(), j::json!(s.admin_user_id));
                if let Some(f) = fields.as_object() { o.extend(f.clone()); }
                let json = serde_json::Value::Object(o).to_string();
                answered(&s, *c, ch, Duration::from_secs(8), || s.send_raw_level2(json.as_bytes(), ch, *c, 8, 0)).await?
            }
        };
        match code {
            Some(0) => {}
            Some(c) => return Err(Error::Other(format!("the HomeBase refused it (code {c})"))),
            // No answer: done only if the station's own table now shows the value.
            None => if !confirmed_by_table(core, sn, plan).await {
                return Err(Error::Timeout("the HomeBase didn't confirm it (the camera may be asleep or out of reach)".into()));
            },
        }
    }
    let i = core.info(sn).await?;
    if let Some(ch) = i.channel {
        for (id, v) in &plan.table { core.stations.tables.update(&i.station_sn, ch, *id, v); }
    }
    (core.log)(&format!("[settings {}] {what} confirmed by the station", tail4(sn)));
    Ok(())
}

/// Ask the station for its table again and check the values `plan` changes (by its own check where it has one; 1271
/// by whether a snooze is on).
async fn confirmed_by_table(core: &Arc<Core>, sn: &str, plan: &Plan) -> bool {
    if plan.table.is_empty() { return false; }
    let Ok(i) = core.info(sn).await else { return false };
    let Some(ch) = i.channel else { return false };
    let Some(t) = table(core, sn, &i.station_sn, true).await else { return false };
    let t = t.of(ch);
    if let Some(check) = &plan.check { return check(&t); }
    let now = now_sec();
    plan.table.iter().all(|(id, want)| {
        let got = t.get(id).map(|s| s.trim());
        if *id == specs::SNOOZE { specs::snooze_of(got, now).is_some() == specs::snooze_of(Some(want), now).is_some() } else { got == Some(want.as_str()) }
    })
}

/// Change one setting; returns the params to store in the cloud.
pub(crate) async fn set(core: &Arc<Core>, sn: &str, key: &str, value: i64) -> Result<Vec<CloudParam>, Error> {
    let c = ctx(core, sn).await?;
    let plan = specs::plan(key, value, &c)?;
    run(core, sn, &plan, key).await?;
    Ok(plan.cloud)
}

/// Snooze (minutes > 0) or cancel (0); returns the snooze now in force and the params to store in the cloud.
pub(crate) async fn snooze(core: &Arc<Core>, sn: &str, minutes: i64) -> Result<(Option<Snooze>, Vec<CloudParam>), Error> {
    let c = ctx(core, sn).await?;
    if !specs::can_snooze(&c.model) { return Err(Error::Other("this camera can't be snoozed from here".into())); }
    let plan = specs::snooze_plan(&c, minutes)?;
    run(core, sn, &plan, &if minutes > 0 { format!("snooze {minutes} min") } else { "snooze cancelled".into() }).await?;
    Ok(((minutes > 0).then_some(Snooze { start_sec: c.now_sec, minutes }), plan.cloud))
}

// ---- activity zones ([`crate::zone_specs`]) ------------------------------------------------------------------------

/// The camera's activity zones, or None when the model has none here (or it isn't on a HomeBase).
pub(crate) async fn zones(core: &Arc<Core>, sn: &str, fresh: bool) -> Result<Option<ActivityZones>, Error> {
    let i = core.info(sn).await?;
    if zone_specs::limits(i.model()).is_none() || !i.attached() { return Ok(None); }
    let (p, from_station) = params(core, sn, fresh).await?;
    Ok(zone_specs::read(i.model(), &p, from_station))
}

/// Replace one list of zones; returns the params to store in the cloud.
pub(crate) async fn set_zones(core: &Arc<Core>, sn: &str, list: &ZoneList) -> Result<Vec<CloudParam>, Error> {
    // Read the table fresh: another app may have changed the zones, and the S4's cloud upload carries its other lens
    // and positions as held. Those are only in the station's table (not the cloud copy), so an S4 write waits for it.
    let from_station = params(core, sn, true).await.map(|p| p.1).unwrap_or(false);
    if zone_specs::limits(core.info(sn).await?.model()).is_some_and(|l| l.per_position) && !from_station {
        return Err(Error::Other("the HomeBase's own table hasn't arrived yet, so the S4's other lens can't be kept; try again in a moment".into()));
    }
    let c = ctx(core, sn).await?;
    let plan = zone_specs::plan(&c, list)?;
    let at = list.position.map(|p| format!(", position {p}")).unwrap_or_default();
    run(core, sn, &plan, &format!("activity zones (lens {}{at}, {} zones)", list.lens as i32, list.zones.len())).await?;
    Ok(plan.cloud)
}

// ---- Wi-Fi signal test (S4, read-only) ----------------------------------------------------------------------------

const NOTIFY_PAYLOAD: u16 = 1351;
const WIFI_SIGNAL: u16 = 1405;

/// A bare 1405 on the camera's channel (the plugin's v1). The camera answers `1351 {cmd:1405, payload:{value: dBm}}` at
/// once (possibly a cached value), then again ~11 s later with the measurement (probes-2.md Q8). `first` gets the
/// quick answer; returns the second, or the first when no second comes within 16 s.
pub(crate) async fn signal_test(core: &Arc<Core>, sn: &str, first: impl Fn(i64) + Send + 'static) -> Result<i64, Error> {
    let i = core.info(sn).await?;
    if specs::family(i.model()) != Some(specs::S4) { return Err(Error::Other("the signal test is offered for the S4 only".into())); }
    let ch = core.camera_channel(sn).await?;
    let s = core.control_session(sn).await?;
    if !s.has_level2_key() { s.await_level2(Duration::from_secs(8)).await; }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<i64>();
    let tx = Mutex::new(tx);
    let _g = s.add_frame_listener(Arc::new(move |f: &P2PFrame| {
        if f.command_id == NOTIFY_PAYLOAD && j::i(f.j("cmd")) == Some(WIFI_SIGNAL as i32) {
            if let Some(v) = f.j("payload").and_then(|p| j::l(p.get("value"))) { let _ = tx.lock().unwrap().send(v); }
        }
    }));
    if !s.send_command(WIFI_SIGNAL, ch) { return Err(Error::Other("the signal test wasn't sent (session not ready)".into())); }
    let v1 = match tokio::time::timeout(Duration::from_secs(8), rx.recv()).await {
        Ok(Some(v)) => v,
        _ => return Err(Error::Timeout("the camera didn't answer the signal test".into())),
    };
    first(v1);
    Ok(match tokio::time::timeout(Duration::from_secs(16), rx.recv()).await { Ok(Some(v)) => v, _ => v1 })
}
