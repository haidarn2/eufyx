//! Read-only diagnostics, sent exactly as the eufy app's own plugin scripts send them (probe use only):
//!  - S4 Wi-Fi dashboard: 1350 `{cmd: 60014 WIFI_DASHBOARD_GET_STATUS, payload: {}}` on the camera channel;
//!  - HomeBase storage tasks: 1350 `{cmd: 1307 DISHMRG, payload: {cmd: 11052 GET_STORAGE_TASK_LIST, version: 0,
//!    body: {status: "", task_type: "", limit: 50, offset: 0}, transaction}}` on channel 255;
//!  - HomeBase signal list: the bare command 1274 APP_CMD_GET_DEVS_RSSI_LIST, no parameters;
//!  - AI chip status (61500) and MultiBridge link (60012): stored params, read from the device records (nothing sent).

use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::backend::Core;
use crate::json as j;
use crate::p2p::{P2PFrame, P2PSession};
use crate::station_info::redact;

const WIFI_DASHBOARD_GET_STATUS: i32 = 60014;
const DISHMRG_NOTIFY: i32 = 1307;
const GET_STORAGE_TASK_LIST: i32 = 11052;
const GET_DEVS_RSSI_LIST: u16 = 1274;
const AI_CARD_STATUS: i32 = 61500;
const MB_CONNECT_INFO: i32 = 60012;

/// Every non-media frame for `wait` after `send` runs: its command, channel and JSON (secrets masked) or result code.
async fn collect(s: &Arc<P2PSession>, wait: Duration, send: impl FnOnce() -> bool) -> Vec<String> {
    let got = Arc::new(Mutex::new(Vec::<String>::new()));
    let g2 = got.clone();
    let _g = s.add_frame_listener(Arc::new(move |f: &P2PFrame| {
        let line = if let Some(v) = &f.json {
            let mut t = redact(v).to_string();
            if t.len() > 3000 { t.truncate(3000); t.push('…'); }
            format!("frame {} ch {}: {t}", f.command_id, f.channel)
        } else if let Some(code) = P2PSession::result_code(f) {
            format!("frame {} ch {}: result {code}", f.command_id, f.channel)
        } else { return };
        g2.lock().unwrap().push(line);
    }));
    if !send() { return vec!["not sent (session not ready)".into()]; }
    tokio::time::sleep(wait).await;
    let out = got.lock().unwrap().clone();
    if out.is_empty() { vec![format!("no answer within {} s", wait.as_secs())] } else { out }
}

fn param(params: &std::collections::BTreeMap<i32, String>, id: i32) -> String {
    match params.get(&id) {
        Some(v) => match j::parse(v) { Some(jv) => redact(&jv).to_string(), None => v.clone() },
        None => "not in the device record".into(),
    }
}

pub(crate) async fn reads(core: &Arc<Core>, cam_sn: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let cam = match core.info(cam_sn).await { Ok(i) => i, Err(e) => return vec![("camera".into(), vec![format!("{e}")])] };
    let st = cam.station_sn.clone();
    let hb = core.info(&st).await.ok();
    out.push(("AI chip status (61500, stored)".into(), vec![hb.as_ref().map(|h| param(&h.params, AI_CARD_STATUS)).unwrap_or_else(|| "no HomeBase record".into())]));
    out.push(("MultiBridge link (60012, stored)".into(), vec![param(&cam.params, MB_CONNECT_INFO)]));

    let s = match core.control_session(&st).await { Ok(s) => s, Err(e) => { out.push(("session".into(), vec![format!("{e}")])); return out; } };
    if !s.has_level2_key() { s.await_level2(Duration::from_secs(8)).await; }
    let ch = match core.camera_channel(cam_sn).await { Ok(c) => c, Err(e) => { out.push(("camera channel".into(), vec![format!("{e}")])); return out; } };
    let l2 = s.has_level2_key();
    let set = |command: i32, channel: u8, payload: Value| if l2 { s.send_control_level2(command, channel, payload, 0) } else { s.send_set_payload_level1(command, payload, channel) };

    let r = collect(&s, Duration::from_secs(8), || set(WIFI_DASHBOARD_GET_STATUS, ch, j::json!({}))).await;
    out.push(("S4 Wi-Fi dashboard (60014)".into(), r));

    let tx = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() % 9_000_000 + 1) as i64;
    let body = j::json!({"cmd": GET_STORAGE_TASK_LIST, "version": 0, "body": {"status": "", "task_type": "", "limit": 50, "offset": 0}, "transaction": tx});
    let r = collect(&s, Duration::from_secs(8), || set(DISHMRG_NOTIFY, 255, body)).await;
    out.push(("HomeBase storage tasks (1307/11052)".into(), r));

    let r = collect(&s, Duration::from_secs(8), || s.send_command(GET_DEVS_RSSI_LIST, 255)).await;
    out.push(("HomeBase signal list (1274)".into(), r));
    out
}
