//! eufy's push payloads (Kotlin `PushEvents.kt`, the SDK's `normalizePushEvent`): the event in a push, and the
//! push picture's v1 encryption.

use serde_json::{Map, Value};

use crate::bytes::{hex, now_ms};
use crate::json as j;

/// A eufy push, normalized.
#[derive(Clone, Debug, Default)]
pub struct PushEvent {
    pub device_sn: Option<String>,
    pub station_sn: Option<String>,
    /// eufy's event code (3101 motion, 3102 person, 3103 ring, ...).
    pub code: Option<i64>,
    /// "motion" | "person" | "ring" | "pet" | "vehicle" | "sound" | "crying" | "package" | "stranger" | "alarm" | "other"
    pub kind: String,
    pub picture_url: Option<String>,
    pub unique_id: Option<String>,
    /// When Google says it was sent (epoch ms).
    pub sent_ms: i64,
    /// Station cipher id for an encrypted picture, if given.
    pub cipher: Option<i64>,
    /// The message's own text when eufy put one in (title / content).
    pub title: Option<String>,
    pub body: Option<String>,
    /// A recognised face: the station's person id, and the name if the push carries one.
    pub person_id: Option<String>,
    pub person_name: Option<String>,
    /// The station's id for the recording this event made.
    pub record_id: Option<String>,
    /// The camera's name as eufy sent it.
    pub device_name: Option<String>,
    /// The recording's file on the station (`/zx/…/CameraNN/…/<start>.zxvideo`), when the push carries it.
    pub file_path: Option<String>,
}

/// One push as Google delivered it: eufy's key/value pairs, Google's id for it, and when it was sent (ms).
#[derive(Clone, Debug, Default)]
pub struct PushMessage {
    pub app_data: Vec<(String, String)>,
    pub message_id: Option<String>,
    pub sent_ms: Option<i64>,
}

/// base64 of NUL-terminated JSON, or JSON as is.
fn decode_payload(v: &str) -> Option<Value> {
    let t = v.trim();
    if t.starts_with('{') || t.starts_with('[') {
        return j::parse(t);
    }
    use base64::Engine;
    match base64::engine::general_purpose::STANDARD.decode(t) {
        Ok(raw) => {
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            j::parse(&String::from_utf8_lossy(&raw[..end])).or_else(|| j::parse(t))
        }
        Err(_) => j::parse(t),
    }
}

fn non_blank(s: Option<String>) -> Option<String> { s.filter(|x| !x.trim().is_empty()) }

/// Parse a push into an event; None when it isn't one of eufy's event pushes.
pub fn parse(m: &PushMessage) -> Option<PushEvent> {
    let mut top = Map::new();
    for (k, v) in &m.app_data {
        if k == "payload" {
            if let Some(p) = decode_payload(v) {
                top.insert(k.clone(), p);
            }
        } else {
            top.insert(k.clone(), Value::String(v.clone()));
        }
    }
    let mut levels: Vec<Map<String, Value>> = vec![];
    let mut cur = Some(Value::Object(top));
    while let Some(Value::Object(o)) = cur {
        let next = match o.get("payload") {
            Some(Value::Object(n)) => Some(Value::Object(n.clone())),
            Some(Value::String(s)) => j::parse(s).filter(Value::is_object),
            _ => None,
        };
        levels.push(o);
        cur = next;
        if levels.len() > 8 {
            break;
        }
    }
    let p = levels.last()?;
    let deepest = |key: &str| levels.iter().rev().find_map(|l| non_blank(j::s(l.get(key))));
    let code = j::l(p.get("event_type")).or_else(|| j::l(p.get("a")));
    let device = deepest("device_sn").or_else(|| j::s(p.get("s")));
    let station = deepest("station_sn");
    if device.is_none() && station.is_none() {
        return None;
    }
    Some(PushEvent {
        device_sn: device,
        station_sn: station,
        code,
        kind: kind_of(code).to_string(),
        picture_url: non_blank(j::s(p.get("pic_url")).or_else(|| j::s(p.get("thumbnail")))),
        unique_id: j::s(p.get("unique_id")),
        sent_ms: m.sent_ms.unwrap_or_else(now_ms),
        cipher: j::l(p.get("cipher")).or_else(|| j::l(p.get("k"))),
        title: deepest("title"),
        body: deepest("content").or_else(|| deepest("body")),
        person_id: deepest("person_id").filter(|x| x != "0" && x != "-1"),
        // eufy sends the recognised person's name as nick_name (with person_id).
        person_name: deepest("nick_name").or_else(|| deepest("person_name")).or_else(|| deepest("face_name")),
        record_id: non_blank(j::plain_text(p.get("record_id"))).filter(|x| x != "0"),
        device_name: non_blank(j::s(p.get("name"))),
        file_path: deepest("file_path").filter(|x| x.ends_with(".zxvideo")),
    })
}

/// The message for the log: the innermost payload, picture URLs cut at their query, serials masked, long values
/// trimmed.
pub fn describe(m: &PushMessage) -> String {
    let url = regex_lite::Regex::new(r#"(https?://[^\s"?]+)\?[^\s"]*"#).unwrap();
    let mut parts = vec![];
    for (k, v) in &m.app_data {
        let text = if k == "payload" { decode_payload(v).map(|p| p.to_string()).unwrap_or_else(|| v.clone()) } else { v.clone() };
        let mut t = mask_serials(&url.replace_all(&text, "$1?…"));
        if t.chars().count() > 1500 {
            t = t.chars().take(1500).collect::<String>() + "…";
        }
        parts.push(format!("{k}={t}"));
    }
    parts.join(" ")
}

/// eufy serial numbers (T8172P…) in text, all but their last 4 characters hidden.
pub fn mask_serials(s: &str) -> String {
    let re = regex_lite::Regex::new(r"\b([A-Z][0-9A-Z]{11})([0-9A-Z]{4})\b").unwrap();
    re.replace_all(s, "…$2").into_owned()
}

pub fn kind_of(code: Option<i64>) -> &'static str {
    match code {
        Some(3101 | 14 | 3306 | 3308) => "motion",
        Some(3102 | 3111) => "person",
        Some(3112) => "stranger",
        Some(3103) => "ring",
        Some(3104) => "crying",
        Some(3105) => "sound",
        Some(3106 | 3108 | 3109 | 3110) => "pet",
        Some(3107) => "vehicle",
        Some(3301 | 3302 | 3304) => "package",
        Some(10 | 16) => "alarm",
        _ => "other",
    }
}

// ---- push pictures ----------------------------------------------------------------------------

const V1_PREFIX: &[u8] = b"eufysecurity";

/// Unwrap a v1-encrypted push picture (the first 256 bytes after the header are AES-128-ECB); others as they are.
pub fn decode_picture(data: &[u8], p2p_did: Option<&str>) -> Vec<u8> {
    let Some(did) = p2p_did else { return data.to_vec() };
    if data.len() < 41 || &data[..12] != V1_PREFIX {
        return data.to_vec();
    }
    let latin1 = |b: &[u8]| b.iter().map(|&c| c as char).collect::<String>();
    let serial = latin1(&data[13..29]);
    let code = latin1(&data[30..40]);
    let mut other = data[41..].to_vec();
    let n = 256.min(other.len() - other.len() % 16);
    let Some(key) = image_key(&serial, did, &code) else { return data.to_vec() };
    let mut k = key.into_bytes();
    k.resize(16, 0);
    let dec = crate::crypto::aes_ecb(false, &k, &other[..n]);
    other[..n].copy_from_slice(&dec);
    other
}

fn id_suffix(p2p_did: &str) -> i32 {
    let re = regex_lite::Regex::new(r"^[A-Z]+-(\d+)-[A-Z]+$").unwrap();
    let Some(c) = re.captures(p2p_did) else { return 0 };
    let d: Vec<i32> = c[1].bytes().map(|b| (b - b'0') as i32).collect();
    if d.len() < 6 {
        return 0;
    }
    let (n1, n2, n3, n4) = (d[0], d[1], d[3], d[5]);
    let mut r = n1 + n2 + n3;
    if n3 < 5 {
        r += n3;
    }
    r + n4
}

fn image_key(serial: &str, p2p_did: &str, code: &str) -> Option<String> {
    use md5::Digest as _;
    let nr = (serial.chars().last()?.to_digit(16)? as usize + 10) % 10;
    let base_code = format!("{}{}", serial.get(nr..)?, id_suffix(p2p_did));
    let digits: i64 = code.get(2..).and_then(|c| regex_lite::Regex::new(r"^\s*\d+").unwrap().find(c).and_then(|m| m.as_str().trim().parse().ok())).unwrap_or(0);
    let seed = hex(&md5::Md5::digest(format!("{}{}", 1000 - id_suffix(p2p_did), digits).as_bytes())).to_uppercase();
    let digest = sha2::Sha256::digest(format!("01{base_code}{seed}").as_bytes());
    let mut h: Vec<i32> = digest.iter().map(|&b| b as i32).collect();
    let start = h[10];
    for i in 0..32 {
        let byte = h[i];
        let fixed = if i < 31 { h[i + 1] } else { start };
        if i == 31 || i & 1 != 0 {
            h[10] = fixed;
            if 126 < byte || 126 < h[10] {
                h[i] = if byte < h[10] || byte - h[10] == 0 { h[10] - byte } else { byte - h[10] };
            }
        } else if byte < 125 || fixed < 125 {
            h[i] = fixed + byte;
        }
    }
    // Buffer.from(array) keeps the low byte of each entry.
    Some(h[16..32].iter().map(|x| format!("{:02X}", x & 0xFF)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of the HomeBase's own event notice (1351 / cmd 2037), seen 2026-12-08; serials made up.
    fn push(inner: &str) -> PushMessage {
        PushMessage { app_data: vec![("payload".into(), format!(r#"{{"payload":{inner}}}"#))], message_id: Some("id".into()), sent_ms: Some(1_796_744_912_000) }
    }

    #[test]
    fn recording_file_is_taken() {
        let e = parse(&push(r#"{"msg_type":18,"event_type":3102,"device_sn":"T8172P0000000001","name":"S4","channel":6,"cipher":0,"record_id":2026120800208,"file_path":"/zx/hdd_data1/Camera06/202612/20261208104828/20261208104828.zxvideo"}"#)).unwrap();
        assert_eq!(e.kind, "person");
        assert_eq!(e.file_path.as_deref(), Some("/zx/hdd_data1/Camera06/202612/20261208104828/20261208104828.zxvideo"));
        assert_eq!(e.record_id.as_deref(), Some("2026120800208"));
        assert_eq!(e.device_sn.as_deref(), Some("T8172P0000000001"));
        assert_eq!(e.device_name.as_deref(), Some("S4"));
        assert_eq!(e.sent_ms, 1_796_744_912_000);
    }

    #[test]
    fn other_files_are_not_recordings() {
        let e = parse(&push(r#"{"event_type":3101,"device_sn":"T8160P0000000001","file_path":"/zx/hdd_data1/Camera05/202612/20261208104828/snapshort.jpg"}"#)).unwrap();
        assert!(e.file_path.is_none());
        assert_eq!(e.kind, "motion");
    }

    #[test]
    fn base64_payload_with_nested_string() {
        use base64::Engine;
        let inner = r#"{"payload":"{\"event_type\":3103,\"station_sn\":\"T8030P0000000002\",\"pic_url\":\"https://x/y.jpg\",\"nick_name\":\"Sam\",\"person_id\":\"7\"}","title":"Front door"}"#;
        let mut raw = inner.as_bytes().to_vec();
        raw.push(0);
        let b = base64::engine::general_purpose::STANDARD.encode(raw);
        let m = PushMessage { app_data: vec![("payload".into(), b), ("type".into(), "1".into())], message_id: None, sent_ms: Some(5) };
        let e = parse(&m).unwrap();
        assert_eq!(e.kind, "ring");
        assert_eq!(e.station_sn.as_deref(), Some("T8030P0000000002"));
        assert!(e.device_sn.is_none());
        assert_eq!(e.picture_url.as_deref(), Some("https://x/y.jpg"));
        assert_eq!(e.title.as_deref(), Some("Front door"));
        assert_eq!(e.person_name.as_deref(), Some("Sam"));
        assert_eq!(e.person_id.as_deref(), Some("7"));
    }

    #[test]
    fn not_an_event() {
        let m = PushMessage { app_data: vec![("payload".into(), r#"{"payload":{"msg":"hello"}}"#.into())], ..Default::default() };
        assert!(parse(&m).is_none());
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of(Some(3107)), "vehicle");
        assert_eq!(kind_of(Some(3108)), "pet");
        assert_eq!(kind_of(Some(3302)), "package");
        assert_eq!(kind_of(None), "other");
    }

    #[test]
    fn describe_masks_serials_and_urls() {
        let d = describe(&push(r#"{"device_sn":"T8172P0000000001","pic_url":"https://a.b/c.jpg?X-Amz-Signature=abc"}"#));
        assert!(!d.contains("T8172P000000"), "{d}");
        assert!(d.contains("…0001"), "{d}");
        assert!(!d.contains("Signature"), "{d}");
    }

    #[test]
    fn plain_pictures_pass_through() {
        assert_eq!(decode_picture(b"\xFF\xD8\xFFrest-of-a-jpeg-that-is-long-enough-to-check", Some("ABC-123456-XYZ")), b"\xFF\xD8\xFFrest-of-a-jpeg-that-is-long-enough-to-check");
        assert_eq!(id_suffix("ABCD-123456-EFGH"), 1 + 2 + 4 + 4 + 6);
        assert_eq!(id_suffix("nope"), 0);
    }

    #[test]
    fn encrypted_picture_header_is_stripped() {
        let mut d = b"eufysecurity:T8172P0000000001:0012345678:".to_vec();
        d.extend_from_slice(&[0u8; 40]);
        let out = decode_picture(&d, Some("ABCD-123456-EFGH"));
        assert_eq!(out.len(), 40);
    }
}
