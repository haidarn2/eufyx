//! The HomeBase's face roster, read-only: `person_basic_info` (one row per person: `person_id`, `name`, `update_time`;
//! eufy names unfamiliar faces "StrangerN") and `face_feature_info` (the face pictures it keeps: `person_id`,
//! `face_picture_content` = a file on the station's drive, `create_time`, `update_time`), each read whole with
//! CMD_DATABASE inner 10000 and `need_ai:1`. A face picture comes with CMD_DATABASE_IMAGE (1308), like an event's.
//!
//! Names and pictures are personal: kept in memory only (never written to disk, never logged).

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::{Error, Person, Picture, Result};
use crate::backend::{Backend, Core};
use crate::json as j;
use crate::station_db::{self, FULL_TABLE};

/// A station's roster as last read: the people, and each person's newest face picture file.
#[derive(Clone)]
struct Roster { at: Instant, people: Arc<Vec<Person>>, pictures: Arc<HashMap<String, String>> }

fn rosters() -> &'static Mutex<HashMap<String, Roster>> {
    static R: std::sync::OnceLock<Mutex<HashMap<String, Roster>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

fn pictures() -> &'static Mutex<HashMap<String, Arc<Vec<u8>>>> {
    static P: std::sync::OnceLock<Mutex<HashMap<String, Arc<Vec<u8>>>>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}

/// eufy's name for an unfamiliar face ("Stranger12", any case), or no name at all.
pub(crate) fn is_stranger_name(name: &str) -> bool {
    let n = name.trim();
    n.is_empty() || (n.len() > 8 && n.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("stranger")) && n[8..].chars().all(|c| c.is_ascii_digit()))
        || n.eq_ignore_ascii_case("stranger")
}

/// A face picture the station may hand out: an absolute path on its drive, a .jpg, nothing that climbs out.
pub(crate) fn face_file_ok(p: &str) -> bool {
    static RE: std::sync::OnceLock<regex_lite::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex_lite::Regex::new(r"^/[A-Za-z0-9_./-]+\.(jpg|jpeg|JPG|JPEG)$").unwrap()).is_match(p) && !p.contains("..")
}

/// When a face picture was taken: the 14-digit `yyyyMMddHHmmss` its file name starts with
/// (`…/facepic/<n>/20260919183328_0_904_…jpg`), as "yyyy-MM-dd HH:mm:ss".
pub(crate) fn file_time(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let d = name.get(..14)?;
    if !d.bytes().all(|c| c.is_ascii_digit()) || name.as_bytes().get(14).map(|c| c.is_ascii_digit()).unwrap_or(false) { return None; }
    Some(format!("{}-{}-{} {}:{}:{}", &d[..4], &d[4..6], &d[6..8], &d[8..10], &d[10..12], &d[12..14]))
}

fn full_table_query() -> Value {
    j::json!({
        "count": 2000, "start_date": "", "end_date": "", "start_id": 0, "end_id": 1, "flag": 0,
        "need_ai": 1, "res_unzip": 1, "update_time": "0", "start_time": "0", "alarm_id": "",
    })
}

/// The rows of `table` in an answer: the answer's rows themselves, or (when the station answers with table groups)
/// the group named `table`.
pub(crate) fn table_rows(rows: &[Value], table: &str) -> Vec<Value> {
    if rows.iter().any(|r| r.get("table_name").is_some()) {
        rows.iter().find(|g| j::sr(g.get("table_name")) == Some(table)).and_then(|g| j::arr(g.get("payload")).cloned()).unwrap_or_default()
    } else {
        rows.to_vec()
    }
}

/// Build the roster from the two tables: named people first (by name), then the others, most recently seen first.
pub(crate) fn roster_of(persons: &[Value], faces: &[Value]) -> (Vec<Person>, HashMap<String, String>) {
    struct Acc { count: usize, newest: Option<String>, file: Option<(String, String)>, seen: Vec<String> }
    let mut by: HashMap<String, Acc> = HashMap::new();
    for f in faces {
        let Some(id) = j::plain_text(f.get("person_id")).filter(|s| s != "0" && s != "-1") else { continue };
        let a = by.entry(id).or_insert(Acc { count: 0, newest: None, file: None, seen: Vec::new() });
        a.count += 1;
        if let Some(t) = j::sr(f.get("face_picture_content")).and_then(file_time).or_else(|| j::s(f.get("create_time")).filter(|t| t.len() >= 19 && !t.starts_with("0000"))) {
            a.seen.push(t);
        }
        let when = j::s(f.get("create_time")).or_else(|| j::s(f.get("update_time"))).unwrap_or_default();
        if a.newest.as_ref().map(|n| when > *n).unwrap_or(true) { a.newest = Some(when.clone()); }
        if let Some(file) = j::s(f.get("face_picture_content")).filter(|p| face_file_ok(p)) {
            if a.file.as_ref().map(|(w, _)| when >= *w).unwrap_or(true) { a.file = Some((when, file)); }
        }
    }
    let mut people = Vec::new();
    let mut files = HashMap::new();
    for p in persons {
        let Some(id) = j::plain_text(p.get("person_id")).filter(|s| s != "0" && s != "-1") else { continue };
        let name = j::s(p.get("name")).map(|n| n.trim().to_string()).filter(|n| !is_stranger_name(n));
        let a = by.get(&id);
        let updated = j::s(p.get("update_time")).filter(|t| !t.is_empty() && !t.starts_with("0000"));
        let last_seen = match (a.and_then(|a| a.newest.clone()).filter(|t| !t.is_empty()), updated) {
            (Some(x), Some(y)) => Some(if x > y { x } else { y }),
            (x, y) => x.or(y),
        };
        if let Some((_, f)) = a.and_then(|a| a.file.clone()) { files.insert(id.clone(), f); }
        let mut seen = a.map(|a| a.seen.clone()).unwrap_or_default();
        seen.sort_by(|x, y| y.cmp(x));
        seen.dedup();
        people.push(Person { has_picture: files.contains_key(&id), faces: a.map(|a| a.count).unwrap_or(0), id, name, last_seen, seen_at: seen });
    }
    people.sort_by(|a, b| match (&a.name, &b.name) {
        (Some(x), Some(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.last_seen.cmp(&a.last_seen),
    });
    (people, files)
}

async fn roster(core: &Arc<Core>, sn: &str, fresh: bool) -> Result<Roster> {
    let station_sn = core.info(sn).await?.station_sn;
    if !fresh {
        if let Some(r) = rosters().lock().unwrap().get(&station_sn) { if r.at.elapsed() < Duration::from_secs(600) { return Ok(r.clone()); } }
    }
    let (core2, sn2, st2) = (core.clone(), sn.to_string(), station_sn.clone());
    let (persons, faces): (Vec<Value>, Vec<Value>) = core.db.shared(&format!("faces|{station_sn}|{fresh}"), async move {
        core2.db.queued(&st2, async {
            let p = station_db::read(&core2, &sn2, "person_basic_info", FULL_TABLE, |_| full_table_query()).await?;
            let f = station_db::read(&core2, &sn2, "face_feature_info", FULL_TABLE, |_| full_table_query()).await?;
            Ok::<_, Error>((table_rows(&p, "person_basic_info"), table_rows(&f, "face_feature_info")))
        }).await
    }).await?;
    let (people, files) = roster_of(&persons, &faces);
    let r = Roster { at: Instant::now(), people: Arc::new(people), pictures: Arc::new(files) };
    rosters().lock().unwrap().insert(station_sn, r.clone());
    Ok(r)
}

impl Backend {
    /// The face roster of the camera's HomeBase (read-only): named people first, then unnamed faces, most recently
    /// seen first. Cached 10 minutes (`fresh` reads again).
    pub async fn faces(&self, sn: &str, fresh: bool) -> Result<Vec<Person>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move { Ok(roster(&c, &sn, fresh).await?.people.as_ref().clone()) }).await
    }

    /// A person's newest face picture (memory cache only); None when the station keeps none for them.
    pub async fn face_picture(&self, sn: &str, person_id: &str) -> Result<Option<Picture>> {
        let (c, sn, id) = (self.core.clone(), sn.to_string(), person_id.to_string());
        self.run(async move {
            let r = roster(&c, &sn, false).await?;
            let Some(file) = r.pictures.get(&id).cloned() else { return Ok(None) };
            if let Some(b) = pictures().lock().unwrap().get(&file) { return Ok(Some(Picture { jpeg: b.as_ref().clone(), taken_at: None })); }
            let station_sn = c.info(&sn).await?.station_sn;
            let (c2, sn2, f2) = (c.clone(), sn.clone(), file.clone());
            let jpeg = c.db.shared(&format!("face|{file}"), async move {
                c2.db.queued(&station_sn, async {
                    let s = c2.control_session(&sn2).await?;
                    s.request_image(&f2, Duration::from_secs(8)).await.map(Arc::new)
                }).await
            }).await?;
            let mut m = pictures().lock().unwrap();
            if m.len() > 120 { m.clear(); }
            m.insert(file, jpeg.clone());
            Ok(Some(Picture { jpeg: jpeg.as_ref().clone(), taken_at: None }))
        }).await
    }

    /// Probe/diagnostics: the shapes of the face picture paths (digits shown as `9`), distinct, at most `n`.
    #[doc(hidden)]
    pub async fn probe_face_paths(&self, sn: &str, n: usize) -> Result<Vec<String>> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move {
            let r = roster(&c, &sn, false).await?;
            let mut v: Vec<String> = r.pictures.values().map(|p| p.chars().map(|ch| if ch.is_ascii_digit() { '9' } else { ch }).collect()).collect();
            v.sort();
            v.dedup();
            v.truncate(n);
            Ok(v)
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_building() {
        let persons = vec![
            j::json!({"person_id": 3, "name": "Stranger3", "update_time": "2026-12-01 10:00:00"}),
            j::json!({"person_id": 1, "name": "Bea", "update_time": "2026-11-01 10:00:00"}),
            j::json!({"person_id": 2, "name": "stranger2", "update_time": "2026-12-05 10:00:00"}),
            j::json!({"person_id": 4, "name": "al", "update_time": ""}),
            j::json!({"person_id": 0, "name": "nobody"}),
        ];
        let faces = vec![
            j::json!({"person_id": 1, "face_picture_content": "/zx/hdd_data1/face/a.jpg", "create_time": "2026-11-02 10:00:00"}),
            j::json!({"person_id": 1, "face_picture_content": "/zx/hdd_data1/face/b.jpg", "create_time": "2026-11-03 10:00:00"}),
            j::json!({"person_id": 3, "face_picture_content": "/zx/hdd_data1/face/c.jpg", "create_time": "2026-12-06 10:00:00"}),
            j::json!({"person_id": 2, "face_picture_content": "../etc/x.jpg", "create_time": "2026-12-05 11:00:00"}),
        ];
        let (people, files) = roster_of(&persons, &faces);
        let ids: Vec<&str> = people.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["4", "1", "3", "2"]);
        assert_eq!(people[1].faces, 2);
        assert_eq!(files.get("1").map(String::as_str), Some("/zx/hdd_data1/face/b.jpg"));
        assert!(people[2].is_stranger() && people[2].has_picture);
        assert_eq!(people[2].last_seen.as_deref(), Some("2026-12-06 10:00:00"));
        assert!(!people[3].has_picture);
        assert!(is_stranger_name("STRANGER12") && is_stranger_name("") && !is_stranger_name("Strangers Inc"));
        // (Byte 8 inside a character: these used to panic.)
        assert!(!is_stranger_name("Sebasti\u{e1}n") && !is_stranger_name("\u{5f20}\u{4f1f}\u{660e}"));
        assert_eq!(file_time("/zx/aidata/ai_feature_picture/facepic/3/20260919183328_0_904_1758321208_123456_cor-1-2-3-4.jpg").as_deref(), Some("2026-09-19 18:33:28"));
        assert_eq!(file_time("/x/APPF_1700000000000_0_cor-1.jpg"), None);
        assert_eq!(people[1].seen_at, vec!["2026-11-03 10:00:00".to_string(), "2026-11-02 10:00:00".to_string()]);
        assert!(face_file_ok("/zx/hdd_data1/face/2026/a_b-1.jpg") && !face_file_ok("/zx/../a.jpg") && !face_file_ok("a.jpg"));
        let grouped = vec![j::json!({"table_name": "person_basic_info", "payload": [{"person_id": 1}]})];
        assert_eq!(table_rows(&grouped, "person_basic_info").len(), 1);
        assert!(table_rows(&grouped, "face_feature_info").is_empty());
    }
}
