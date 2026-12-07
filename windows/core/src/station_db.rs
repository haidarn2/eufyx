//! The HomeBase's own database, read over P2P (Kotlin `StationDb.kt`):
//!  - a day's events: `history_record_info` with inner cmd 10011 (the event album query) and
//!    `start_date = end_date = yyyyMMdd`; `need_ai:0` (no face tables) and `res_unzip:0` (one zlib stream: 19 KiB
//!    instead of ~300–730), falling back to the plain answer; companion table `record_crop_picture_info` gives
//!    `detection_type` bits (1 face, 2 person, 4 vehicle, 8 pet) per `record_id`;
//!  - each camera's latest event picture: inner cmd 10013 → `{device_sn, payload:{crop_hb3_path}}`, then the JPEG with
//!    CMD_DATABASE_IMAGE (1308); an event's picture is `<folder of storage_path>/snapshort.jpg`.
//! The station serves one read at a time (of two sent together from two clients, one gets no answer at all), so
//! reads are serialised per station and time out after 4 s on the LAN (10 s remote), with one more try.

use chrono::{NaiveDate, NaiveDateTime};
use serde_json::Value;
use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::{Error, People, Picture, RecordedEvent};
use crate::backend::Core;
use crate::home_time;
use crate::json as j;

pub(crate) const ALBUM_QUERY: i32 = 10011;
pub(crate) const FULL_TABLE: i32 = 10000;
pub(crate) const EVENT_COUNT_QUERY: i32 = 10013;
const DAY_COUNT: i32 = 250;
const READ_TIMEOUT_LAN: Duration = Duration::from_secs(4);
const READ_TIMEOUT_REMOTE: Duration = Duration::from_secs(10);

pub(crate) fn path_ok(p: &str) -> bool {
    static RE: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex_lite::Regex::new(r"^/zx/[a-z0-9_]+/Camera\d+/\d{6}/\d{14}/\d{14}\.zxvideo$").unwrap()).is_match(p)
}
pub(crate) fn thumb_ok(p: &str) -> bool {
    static RE: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex_lite::Regex::new(r"^/zx/[a-z0-9_]+/Camera\d+/\d{6}/\d{14}/[A-Za-z0-9_]+\.jpg$").unwrap()).is_match(p)
}

struct Day { at: Instant, rows: Arc<Vec<Value>>, crops: Arc<Vec<Value>> }

type SharedRx = tokio::sync::watch::Receiver<Option<Arc<dyn Any + Send + Sync>>>;

#[derive(Default)]
pub(crate) struct StationDb {
    days: Mutex<HashMap<String, Day>>,
    thumb_paths: Mutex<HashMap<String, (Instant, Arc<HashMap<String, String>>)>>,
    images: Mutex<VecDeque<(String, Arc<Vec<u8>>)>>,
    queues: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    picture_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    inflight: Arc<Mutex<HashMap<String, SharedRx>>>,
    no_picture: Mutex<HashMap<String, Instant>>,
}

fn lock_in(map: &Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>, k: &str) -> Arc<tokio::sync::Mutex<()>> {
    map.lock().unwrap().entry(k.to_string()).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))).clone()
}

impl StationDb {
    /// Run `fut` once per key: callers asking for the same thing share it. It runs in its own task, so a caller that
    /// goes away doesn't cut an exchange short (its answer would otherwise be taken by the next read).
    pub async fn shared<T, F>(&self, key: &str, fut: F) -> Result<T, Error>
    where T: Clone + Send + Sync + 'static, F: Future<Output = Result<T, Error>> + Send + 'static {
        let mut rx = {
            let mut m = self.inflight.lock().unwrap();
            match m.get(key) {
                Some(rx) => rx.clone(),
                None => {
                    let (tx, rx) = tokio::sync::watch::channel(None);
                    m.insert(key.to_string(), rx.clone());
                    let inflight = self.inflight.clone();
                    let k = key.to_string();
                    tokio::spawn(async move {
                        // (Also if the read panics: its key left behind would fail every later read of the same thing.)
                        struct Done(Arc<Mutex<HashMap<String, SharedRx>>>, String);
                        impl Drop for Done { fn drop(&mut self) { if let Ok(mut m) = self.0.lock() { m.remove(&self.1); } } }
                        let _done = Done(inflight, k);
                        let r = fut.await;
                        let _ = tx.send(Some(Arc::new(r) as Arc<dyn Any + Send + Sync>));
                    });
                    rx
                }
            }
        };
        let v = rx.wait_for(|v| v.is_some()).await.map_err(|_| Error::Other("read abandoned".into()))?.clone().unwrap();
        v.downcast_ref::<Result<T, Error>>().cloned().unwrap_or_else(|| Err(Error::Other("shared read type".into())))
    }

    pub async fn queued<T>(&self, station_sn: &str, fut: impl Future<Output = T>) -> T {
        let q = lock_in(&self.queues, station_sn);
        let _g = q.lock().await;
        fut.await
    }

    fn image(&self, file: &str) -> Option<Arc<Vec<u8>>> { self.images.lock().unwrap().iter().find(|(f, _)| f == file).map(|(_, b)| b.clone()) }
    fn put_image(&self, file: &str, b: Arc<Vec<u8>>) {
        let mut q = self.images.lock().unwrap();
        q.retain(|(f, _)| f != file);
        q.push_back((file.to_string(), b));
        while q.len() > 40 { q.pop_front(); }
    }
}

/// One table read with a timeout that fits how long a read takes, and one more try (the second asks for the plain
/// answer when `query` cares). A refusal isn't retried.
pub(crate) async fn read(core: &Arc<Core>, sn: &str, table: &str, inner: i32, query: impl Fn(usize) -> Value) -> Result<Vec<Value>, Error> {
    let mut last = None;
    for attempt in 0..2 {
        let session = core.control_session(sn).await?;
        let timeout = if session.path() == Some("LAN") { READ_TIMEOUT_LAN } else { READ_TIMEOUT_REMOTE };
        match session.read_database(Some(table), inner, Some(query(attempt)), timeout).await {
            Ok(rows) => return Ok(rows),
            Err(e) if e.to_string().contains("refused") => return Err(e),
            Err(e) => {
                if attempt == 0 { (core.log)(&format!("[db] {table}: {e} ({} ms), asking once more", timeout.as_millis())); }
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| Error::Other(format!("no answer to the {table} read"))))
}

/// The event album query for one day (`yyyyMMdd`).
pub(crate) fn day_query(day: &str, compressed: bool) -> Value {
    j::json!({
        "count": DAY_COUNT, "start_date": day, "end_date": day, "start_id": 0, "end_id": 1, "flag": 0,
        "need_ai": 0, "res_unzip": if compressed { 0 } else { 1 }, "update_time": "0", "start_time": "0", "alarm_id": "",
    })
}

/// One day's rows for a whole station (`day` = yyyyMMdd); today cached 30 s, other days 10 min.
pub(crate) async fn station_day(core: &Arc<Core>, sn: &str, day: &str, fresh: bool) -> Result<(Arc<Vec<Value>>, Arc<Vec<Value>>), Error> {
    let station_sn = core.info(sn).await?.station_sn;
    let key = format!("{station_sn}|{day}");
    let today = day == home_time::today().format("%Y%m%d").to_string();
    let max_age = Duration::from_millis(if today { 30_000 } else { 600_000 });
    if !fresh {
        if let Some(d) = core.db.days.lock().unwrap().get(&key) { if d.at.elapsed() < max_age { return Ok((d.rows.clone(), d.crops.clone())); } }
    }
    let (core2, sn2, day2, key2) = (core.clone(), sn.to_string(), day.to_string(), key.clone());
    core.db.shared(&format!("day|{key}|{fresh}"), async move {
        let core = core2;
        let groups = core.db.queued(&station_sn, async {
            // Another read may have filled it while this one waited its turn.
            if !fresh {
                if let Some(d) = core.db.days.lock().unwrap().get(&key2) { if d.at.elapsed() < max_age { return Ok(None); } }
            }
            read(&core, &sn2, "history_record_info", ALBUM_QUERY, |attempt| day_query(&day2, attempt == 0)).await.map(Some)
        }).await?;
        let Some(groups) = groups else {
            let d = core.db.days.lock().unwrap();
            let d = d.get(&key2).ok_or_else(|| Error::Other("day cache vanished".into()))?;
            return Ok((d.rows.clone(), d.crops.clone()));
        };
        let table = |name: &str| -> Vec<Value> {
            groups.iter().find(|g| j::sr(g.get("table_name")) == Some(name)).and_then(|g| j::arr(g.get("payload")).cloned()).unwrap_or_default()
        };
        let rows = Arc::new(table("history_record_info"));
        let crops = Arc::new(table("record_crop_picture_info"));
        let mut days = core.db.days.lock().unwrap();
        days.insert(key2.clone(), Day { at: Instant::now(), rows: rows.clone(), crops: crops.clone() });
        // Each entry is a whole station-day of rows: keep the newest dozen reads.
        while days.len() > 12 {
            let oldest = days.iter().min_by_key(|(_, d)| d.at).map(|(k, _)| k.clone()).unwrap();
            days.remove(&oldest);
        }
        Ok((rows, crops))
    }).await
}

/// The station's face roster (`person_basic_info`, inner cmd 10000): person id → name.
pub(crate) async fn people(core: &Arc<Core>, sn: &str) -> Result<People, Error> {
    let station_sn = core.info(sn).await?.station_sn;
    let (core2, sn2, st2) = (core.clone(), sn.to_string(), station_sn.clone());
    let rows: Vec<Value> = core.db.shared(&format!("people|{station_sn}"), async move {
        core2.db.queued(&st2, read(&core2, &sn2, "person_basic_info", FULL_TABLE, |_| j::json!({
            "count": 2000, "start_date": "", "end_date": "", "start_id": 0, "end_id": 1, "flag": 0,
            "need_ai": 1, "res_unzip": 1, "update_time": "0", "start_time": "0", "alarm_id": "",
        }))).await
    }).await?;
    let mut out = People::new();
    for r in rows {
        let Some(id) = j::plain_text(r.get("person_id")) else { continue };
        let Some(name) = j::s(r.get("name")).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) else { continue };
        out.insert(id, name);
    }
    Ok(out)
}

/// The row is a favourite: `has_lock` = 1 (eufy's "lock" against automatic deletion, shown as a star).
pub(crate) fn is_favorite(r: &Value) -> bool { j::l(r.get("has_lock")) == Some(1) }

pub(crate) fn record_id(r: &Value) -> String { j::plain_text(r.get("record_id")).unwrap_or_default() }

fn finished(r: &Value) -> bool { j::s(r.get("end_time")).map(|e| !e.is_empty() && !e.starts_with("0000")).unwrap_or(false) }

fn parse_stamp(s: &str) -> Option<NaiveDateTime> {
    let t = s.trim().replace('T', " ");
    NaiveDateTime::parse_from_str(t.get(..19)?, "%Y-%m-%d %H:%M:%S").ok()
}

/// A row without an end time that started in the last 10 minutes: a recording under way.
fn in_progress(start: &str) -> bool {
    parse_stamp(start).map(|t| (-60..=600).contains(&(home_time::now() - t).num_seconds())).unwrap_or(false)
}

pub(crate) fn sec_of_day(s: &str) -> i32 {
    static RE: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex_lite::Regex::new(r"(\d{2}):(\d{2}):(\d{2})$").unwrap());
    re.captures(s.trim()).map(|c| c[1].parse::<i32>().unwrap_or(0) * 3600 + c[2].parse::<i32>().unwrap_or(0) * 60 + c[3].parse::<i32>().unwrap_or(0)).unwrap_or(0)
}

/// The end in seconds of the START's day: past midnight it runs over 86400 (never before the start).
pub(crate) fn end_sec(start: &str, end: &str) -> i32 {
    let s = sec_of_day(start);
    let d = |x: &str| NaiveDate::parse_from_str(x.trim().get(..10).unwrap_or(""), "%Y-%m-%d").ok();
    let days = match (d(start), d(end)) { (Some(a), Some(b)) => (b - a).num_days(), _ => 0 };
    (sec_of_day(end) + (days * 86_400) as i32).max(s)
}

/// Seconds from the house's midnight starting `ymd` to the house wall-clock time `stamp` (the 24/7 ranges' scale).
pub(crate) fn elapsed_sec(ymd: &str, stamp: &str) -> i32 {
    match (NaiveDate::parse_from_str(ymd, "%Y%m%d").ok(), parse_stamp(stamp)) {
        (Some(day), Some(t)) => (home_time::epoch(t) - home_time::day_start(day)) as i32,
        _ => sec_of_day(stamp),
    }
}

pub(crate) fn elapsed_end_sec(ymd: &str, start: &str, end: &str) -> i32 {
    let s = elapsed_sec(ymd, start);
    let e = if parse_stamp(end).is_some() { elapsed_sec(ymd, end) } else { s + (end_sec(start, end) - sec_of_day(start)) };
    e.max(s)
}

/// detection bits → ["person", "vehicle", "pet"]; nothing recognised → ["motion"].
pub(crate) fn detection_types(bits: i64) -> Vec<String> {
    let mut out = Vec::new();
    if bits & (1 | 2) != 0 { out.push("person".to_string()); }
    if bits & 4 != 0 { out.push("vehicle".into()); }
    if bits & 8 != 0 { out.push("pet".into()); }
    if out.is_empty() { out.push("motion".into()); }
    out
}

/// "yyyy-MM-dd" or "yyyyMMdd" → "yyyyMMdd".
pub(crate) fn normalize_day(day: &str) -> Result<String, Error> {
    let d = day.replace('-', "");
    if d.len() == 8 && d.bytes().all(|c| c.is_ascii_digit()) { Ok(d) } else { Err(Error::Other("day must be yyyy-MM-dd".into())) }
}

pub(crate) async fn events(core: &Arc<Core>, sn: &str, day: &str, fresh: bool) -> Result<Vec<RecordedEvent>, Error> {
    let ymd = normalize_day(day)?;
    let (rows, crops) = station_day(core, sn, &ymd, fresh).await?;
    let mut detected: HashMap<String, i64> = HashMap::new();
    let mut persons: HashMap<String, Vec<String>> = HashMap::new();
    for c in crops.iter() {
        let Some(id) = j::plain_text(c.get("record_id")) else { continue };
        *detected.entry(id.clone()).or_insert(0) |= j::l(c.get("detection_type")).unwrap_or(0);
        // A recognised (or remembered unfamiliar) face: the crop names its person.
        if let Some(p) = j::l(c.get("person_id")).filter(|p| *p > 0) {
            let v = persons.entry(id).or_default();
            if !v.contains(&p.to_string()) { v.push(p.to_string()); }
        }
    }
    let mut out: Vec<RecordedEvent> = Vec::new();
    for r in rows.iter() {
        if j::sr(r.get("device_sn")) != Some(sn) || !path_ok(j::sr(r.get("storage_path")).unwrap_or("")) { continue; }
        let Some(start) = j::s(r.get("start_time")).filter(|s| !s.is_empty()) else { continue };
        let done = finished(r);
        if !done && !in_progress(&start) { continue; }
        let id = record_id(r);
        if out.iter().any(|e| e.id == id) { continue; }
        // Still recording (no end time yet): listed up to now, so it can be played while it's written.
        let end = if done { j::s(r.get("end_time")).unwrap() } else { home_time::now().format("%Y-%m-%d %H:%M:%S").to_string() };
        out.push(RecordedEvent {
            sn: sn.to_string(), start_sec: elapsed_sec(&ymd, &start), end_sec: elapsed_end_sec(&ymd, &start, &end),
            types: detection_types(*detected.get(&id).unwrap_or(&0)), start, end,
            favorite: is_favorite(r),
            person_ids: persons.get(&id).cloned().unwrap_or_default(),
            id,
        });
    }
    out.sort_by(|a, b| a.start.cmp(&b.start));
    Ok(out)
}

/// The row of one recording (by record id), re-reading the day once if it isn't cached yet.
pub(crate) async fn record_row(core: &Arc<Core>, sn: &str, id: &str) -> Result<Option<Value>, Error> {
    let day = id.get(..8).ok_or_else(|| Error::Other("bad recording id".into()))?;
    if let Some(r) = station_day(core, sn, day, false).await?.0.iter().find(|r| record_id(r) == id) { return Ok(Some(r.clone())); }
    Ok(station_day(core, sn, day, true).await?.0.iter().find(|r| record_id(r) == id).cloned())
}

async fn fetch_image(core: &Arc<Core>, sn: &str, station_sn: &str, file: &str, timeout: Duration) -> Result<Arc<Vec<u8>>, Error> {
    let (core2, sn2, st2, f2) = (core.clone(), sn.to_string(), station_sn.to_string(), file.to_string());
    core.db.shared(&format!("img|{file}"), async move {
        core2.db.queued(&st2, async {
            let s = core2.control_session(&sn2).await?;
            s.request_image(&f2, timeout).await.map(Arc::new)
        }).await
    }).await
}

pub(crate) async fn latest_picture(core: &Arc<Core>, sn: &str) -> Result<Option<Picture>, Error> {
    let station_sn = core.info(sn).await?.station_sn;
    let hit = core.db.thumb_paths.lock().unwrap().get(&station_sn).filter(|(at, _)| at.elapsed() <= Duration::from_secs(20)).map(|(_, m)| m.clone());
    let paths = match hit {
        Some(m) => m,
        None => {
            let (core2, sn2, st2) = (core.clone(), sn.to_string(), station_sn.clone());
            core.db.shared(&format!("thumbs|{station_sn}"), async move {
                core2.db.queued(&st2, async {
                    if let Some((at, m)) = core2.db.thumb_paths.lock().unwrap().get(&st2) { if at.elapsed() <= Duration::from_secs(20) { return Ok(m.clone()); } }
                    let rows = read(&core2, &sn2, "history_record_info", EVENT_COUNT_QUERY, |_| j::json!({})).await?;
                    let mut m = HashMap::new();
                    for r in rows {
                        let Some(dsn) = j::s(r.get("device_sn")) else { continue };
                        if let Some(p) = j::s(j::path(&r, &["payload", "crop_hb3_path"])) { m.insert(dsn, p); }
                    }
                    let m = Arc::new(m);
                    core2.db.thumb_paths.lock().unwrap().insert(st2.clone(), (Instant::now(), m.clone()));
                    Ok(m)
                }).await
            }).await?
        }
    };
    let Some(file) = paths.get(sn).cloned() else { return Ok(None) };
    if !thumb_ok(&file) { return Ok(None); }
    let jpeg = match core.db.image(&file) { Some(b) => b, None => { let b = fetch_image(core, sn, &station_sn, &file, Duration::from_secs(15)).await?; core.db.put_image(&file, b.clone()); b } };
    static RE: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex_lite::Regex::new(r"/(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})/[^/]+$").unwrap());
    let at = re.captures(&file).map(|g| format!("{}-{}-{} {}:{}:{}", &g[1], &g[2], &g[3], &g[4], &g[5], &g[6]));
    Ok(Some(Picture { jpeg: jpeg.as_ref().clone(), taken_at: at }))
}

/// One event's picture: the snapshot in the event's folder on the station's drive, named by a .jpg field of the row
/// if it has one, else `<folder of storage_path>/snapshort.jpg`.
pub(crate) async fn event_picture(core: &Arc<Core>, sn: &str, id: &str) -> Result<Option<Picture>, Error> {
    let Some(row) = record_row(core, sn, id).await? else { return Ok(None) };
    let named = row.as_object().and_then(|o| o.values().filter_map(|v| v.as_str()).find(|s| thumb_ok(s)).map(str::to_string));
    let Some(video) = j::s(row.get("storage_path")) else { return Ok(None) };
    let file = named.unwrap_or_else(|| format!("{}/snapshort.jpg", &video[..video.rfind('/').unwrap_or(0)]));
    if !thumb_ok(&file) { return Ok(None); }
    if let Some(at) = core.db.no_picture.lock().unwrap().get(&file) { if at.elapsed() < Duration::from_secs(600) { return Ok(None); } }
    let station_sn = core.info(sn).await?.station_sn;
    let jpeg = match core.db.image(&file) {
        Some(b) => b,
        None => {
            // Event pictures take this gate first, so only one picture at a time stands in the station queue and a
            // clip or a day read asked for meanwhile goes next.
            let gate = lock_in(&core.db.picture_gates, &station_sn);
            let r = { let _g = gate.lock().await; fetch_image(core, sn, &station_sn, &file, Duration::from_secs(6)).await };
            match r {
                Ok(b) => { core.db.put_image(&file, b.clone()); b }
                Err(_) => { core.db.no_picture.lock().unwrap().insert(file, Instant::now()); return Ok(None); }
            }
        }
    };
    Ok(Some(Picture { jpeg: jpeg.as_ref().clone(), taken_at: j::s(row.get("start_time")) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert!(path_ok("/zx/hdd_data1/Camera06/202612/20261206101010/20261206101010.zxvideo"));
        assert!(thumb_ok("/zx/hdd_data1/Camera06/202612/20261206101010/snapshort.jpg"));
        assert_eq!(normalize_day("2026-12-06").unwrap(), "20261206");
        assert_eq!(detection_types(2), vec!["person"]);
        assert_eq!(detection_types(0), vec!["motion"]);
        assert_eq!(end_sec("2026-12-06 23:59:50", "2026-12-07 00:00:10"), 86_410);
        assert_eq!(sec_of_day("2026-12-06 01:02:03"), 3723);
        assert_eq!(day_query("20261206", true)["res_unzip"], 0);
        assert_eq!(day_query("20261206", false)["need_ai"], 0);
    }
}
