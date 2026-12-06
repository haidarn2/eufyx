//! Event management on the HomeBase: favourites and deleting event recordings (never 24/7 footage). From eufy's
//! HomeBase 3 plugin (`EventVideoToFavoritesParser`, `HbDeleteEventParser`); not tried on the hardware by us.
//!
//! - Favourite: CMD_DATABASE (1306) inner 10002 (PLAYBACK_COLLECTION), sent like a database read:
//!   `{cmd:10002, payload:[{data:[{field:"has_lock", val:"1"|"0"}], id:<record_id>}], transaction}`. The row's
//!   `has_lock` is the flag (eufy keeps a "locked" event from automatic deletion and shows it as a favourite).
//! - Delete: 1350 SET_PAYLOAD with inner cmd 10001 (APP_CMD_EVNETS_DELETE) on the station channel:
//!   `{payload:[…], table:"history_record_info"}`. The plugin passes the app's own list through, so the item shape is
//!   NOT confirmed: we send `{id, record_id}` (both = the row's record_id, as the favourite names a row by `id`). Never
//!   an empty list. Each change is checked by reading the day again.

use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use crate::api::{DeleteOutcome, Error, Result};
use crate::backend::{Backend, Core};
use crate::bytes::tail4;
use crate::json as j;
use crate::p2p::P2PSession;
use crate::station_db::{self, record_id};
use crate::wire::cmd;

pub(crate) const PLAYBACK_COLLECTION: i32 = 10002;
pub(crate) const EVENTS_DELETE: i32 = 10001;
pub(crate) const MAX_DELETE: usize = 50;

/// The favourite write's payload for one row.
pub(crate) fn favorite_payload(record_id: &Value, favorite: bool) -> Value {
    j::json!([{"data": [{"field": "has_lock", "val": if favorite { "1" } else { "0" }}], "id": record_id}])
}

/// The delete command's payload for these rows' record ids (never empty).
pub(crate) fn delete_payload(record_ids: &[Value]) -> Result<Value> {
    if record_ids.is_empty() { return Err(Error::Other("nothing to delete".into())); }
    if record_ids.len() > MAX_DELETE { return Err(Error::Other(format!("at most {MAX_DELETE} events at a time"))); }
    let items: Vec<Value> = record_ids.iter().map(|id| j::json!({"id": id, "record_id": id})).collect();
    Ok(j::json!({"payload": items, "table": "history_record_info"}))
}

/// The row's record id as the station wrote it (a number), found in the day it belongs to.
async fn row_of(core: &Arc<Core>, sn: &str, id: &str) -> Result<Value> {
    let row = station_db::record_row(core, sn, id).await?.ok_or_else(|| Error::Other("that event is no longer on the HomeBase".into()))?;
    if j::sr(row.get("device_sn")) != Some(sn) { return Err(Error::Other("that event belongs to another camera".into())); }
    if !station_db::path_ok(j::sr(row.get("storage_path")).unwrap_or("")) { return Err(Error::Other("not an event recording".into())); }
    row.get("record_id").cloned().filter(|v| !v.is_null()).ok_or_else(|| Error::Other("the event has no record id".into()))
}

/// Send the delete and wait for the station's answer: a 1350 result code on the station channel, or a notify naming
/// the command.
async fn send_delete(session: &Arc<P2PSession>, payload: Value) -> Result<Option<i32>> {
    let (_g, rx) = session.listen_once(|f| {
        if let Some(jv) = f.json.as_ref() {
            if j::i(jv.get("cmd")) == Some(EVENTS_DELETE) {
                return Some(j::i(jv.get("mIntRet")).or_else(|| j::i(jv.get("ret"))).or_else(|| j::i(jv.get("result"))).unwrap_or(0));
            }
            return None;
        }
        if f.command_id == cmd::SET_PAYLOAD && f.channel == 255 { P2PSession::result_code(f) } else { None }
    });
    if !session.has_level2_key() && !session.await_level2(Duration::from_secs(8)).await {
        return Err(Error::Other("the HomeBase session isn't ready (no level-2 key)".into()));
    }
    if !session.send_control_level2(EVENTS_DELETE, 255, payload, 0) { return Err(Error::Other("the delete could not be sent".into())); }
    Ok(tokio::time::timeout(Duration::from_secs(10), rx).await.ok().and_then(|r| r.ok()))
}

impl Backend {
    /// Mark or unmark an event as a favourite, then confirm it from a fresh read of its day. Only on the user's click.
    pub async fn set_favorite(&self, sn: &str, event_id: &str, favorite: bool) -> Result<bool> {
        let (c, sn, id) = (self.core.clone(), sn.to_string(), event_id.to_string());
        self.run(async move {
            let rid = row_of(&c, &sn, &id).await?;
            let station_sn = c.info(&sn).await?.station_sn;
            let code = c.db.queued(&station_sn, async {
                let s = c.control_session(&sn).await?;
                s.database_write(PLAYBACK_COLLECTION, None, favorite_payload(&rid, favorite), Duration::from_secs(6)).await
            }).await?;
            (c.log)(&format!("[events {}] favourite {} answered {code}", tail4(&sn), if favorite { "on" } else { "off" }));
            if code != 0 { return Err(Error::Other(format!("the HomeBase refused the change ({code})"))); }
            let day = &id[..8.min(id.len())];
            let rows = station_db::station_day(&c, &sn, day, true).await?.0;
            let now = rows.iter().find(|r| record_id(r) == id).map(station_db::is_favorite);
            Ok(now.unwrap_or(favorite))
        }).await
    }

    /// Delete event recordings of one camera (at most 50), then read their days again to see which are gone. Only on
    /// the user's confirmed request. 24/7 footage is never touched.
    pub async fn delete_events(&self, sn: &str, event_ids: &[String]) -> Result<DeleteOutcome> {
        let (c, sn, ids) = (self.core.clone(), sn.to_string(), event_ids.to_vec());
        self.run(async move {
            if ids.is_empty() { return Err(Error::Other("nothing to delete".into())); }
            let mut rids = Vec::new();
            for id in &ids { rids.push(row_of(&c, &sn, id).await?); }
            let payload = delete_payload(&rids)?;
            let station_sn = c.info(&sn).await?.station_sn;
            let code = c.db.queued(&station_sn, async {
                let s = c.control_session(&sn).await?;
                send_delete(&s, payload).await
            }).await?;
            (c.log)(&format!("[events {}] delete of {} answered {:?}", tail4(&sn), ids.len(), code));
            let mut days: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for id in &ids { days.entry(id[..8.min(id.len())].to_string()).or_default().push(id.clone()); }
            let mut out = DeleteOutcome { code, ..Default::default() };
            for (day, list) in days {
                let rows = station_db::station_day(&c, &sn, &day, true).await?.0;
                for id in list {
                    if rows.iter().any(|r| record_id(r) == id) { out.remaining.push(id) } else { out.removed.push(id) }
                }
            }
            if let Some(cd) = code { if cd != 0 && out.removed.is_empty() { return Err(Error::Other(format!("the HomeBase refused the delete ({cd})"))); } }
            Ok(out)
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads() {
        assert_eq!(favorite_payload(&j::json!(1234), true).to_string(), r#"[{"data":[{"field":"has_lock","val":"1"}],"id":1234}]"#);
        assert_eq!(favorite_payload(&j::json!(1234), false).to_string(), r#"[{"data":[{"field":"has_lock","val":"0"}],"id":1234}]"#);
        assert_eq!(
            delete_payload(&[j::json!(7), j::json!(9)]).unwrap().to_string(),
            r#"{"payload":[{"id":7,"record_id":7},{"id":9,"record_id":9}],"table":"history_record_info"}"#
        );
        assert!(delete_payload(&[]).is_err());
        assert!(delete_payload(&vec![j::json!(1); 51]).is_err());
        let inner = crate::p2p::database_write_inner(PLAYBACK_COLLECTION, None, favorite_payload(&j::json!(5), true), "123");
        assert_eq!(inner.to_string(), r#"{"cmd":10002,"payload":[{"data":[{"field":"has_lock","val":"1"}],"id":5}],"transaction":"123"}"#);
        assert!(station_db::is_favorite(&j::json!({"has_lock": 1})) && !station_db::is_favorite(&j::json!({"has_lock": 0})));
    }
}
