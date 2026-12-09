//! Registering for eufy's pushes the way the eufy Android app does (Kotlin `FcmRegistrar.kt` + `EufyFirebase.kt`): a
//! Firebase installation in eufy's project, a Google check-in (a device id + secret for the MCS connection), then a
//! GCM `register3` for eufy's sender id. Messages then arrive as plain `app_data` over MCS; no web-push encryption.

use std::time::Duration;

use rand::RngCore;
use serde_json::Value;

use super::proto::{ProtoMessage, ProtoWriter};
use crate::bytes::now_ms;
use crate::json as j;
use crate::Log;

// eufy's Firebase project, as its Android app identifies itself (public values from the SDK).
pub(crate) const PROJECT_ID: &str = "batterycam-3250a";
pub(crate) const API_KEY: &str = "AIzaSyCSz1uxGrHXsEktm7O3_wv-uLGpC9BvXR8";
pub(crate) const APP_ID: &str = "1:348804314802:android:440a6773b3620da7";
pub(crate) const SENDER_ID: &str = "348804314802";
const PACKAGE: &str = "com.oceanwing.battery.cam";
const CERT_SHA1: &str = "F051262F9F99B638F3C76DE349830638555B4A0A";

/// What a push registration leaves behind (kept between runs; the token is what eufy sends to). Secrets: never log.
#[derive(Clone, PartialEq)]
pub struct PushCreds {
    pub fid: String,
    /// Google's check-in ids, as unsigned decimals.
    pub android_id: String,
    pub security_token: String,
    pub fcm_token: String,
    /// When the token was made (epoch ms).
    pub created_at: i64,
}

impl std::fmt::Debug for PushCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PushCreds(device …{}, created {})", tail(&self.android_id), self.created_at)
    }
}

fn tail(s: &str) -> &str { &s[s.len().saturating_sub(4)..] }

impl PushCreds {
    pub(crate) fn to_json(&self) -> Value {
        j::json!({"fid": self.fid, "androidId": self.android_id, "securityToken": self.security_token, "fcmToken": self.fcm_token, "createdAt": self.created_at})
    }
    pub(crate) fn from_json(v: &Value) -> Option<PushCreds> {
        Some(PushCreds {
            fid: j::s(v.get("fid"))?,
            android_id: j::s(v.get("androidId"))?,
            security_token: j::s(v.get("securityToken"))?,
            fcm_token: j::s(v.get("fcmToken"))?,
            created_at: j::l(v.get("createdAt")).unwrap_or(0),
        })
    }
}

pub(crate) struct FcmRegistrar {
    http: reqwest::Client,
    log: Log,
}

fn form(pairs: &[(&str, &str)]) -> String {
    fn enc(s: &str) -> String {
        let mut o = String::with_capacity(s.len());
        for b in s.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => o.push(b as char),
                b' ' => o.push('+'),
                _ => o.push_str(&format!("%{b:02X}")),
            }
        }
        o
    }
    pairs.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
}

impl FcmRegistrar {
    pub fn new(log: Log) -> FcmRegistrar {
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(25)).build().expect("http client");
        FcmRegistrar { http, log }
    }

    /// A whole new registration: installation, check-in, token.
    pub async fn register(&self) -> Result<PushCreds, String> {
        let fid = new_fid();
        let auth = self.install(&fid).await?;
        let (android_id, security_token) = self.checkin().await?;
        let token = self.register3(&fid, &auth, &android_id, &security_token).await?;
        (self.log)(&format!("[push] registered with Google (device …{})", tail(&android_id)));
        Ok(PushCreds { fid, android_id, security_token, fcm_token: token, created_at: now_ms() })
    }

    /// A new token on the same check-in (the MCS login stays the same).
    pub async fn refresh(&self, c: &PushCreds) -> Result<PushCreds, String> {
        let fid = new_fid();
        let auth = self.install(&fid).await?;
        let token = self.register3(&fid, &auth, &c.android_id, &c.security_token).await?;
        (self.log)("[push] new token from Google");
        Ok(PushCreds { fid, fcm_token: token, created_at: now_ms(), ..c.clone() })
    }

    /// Firebase installation: the FIS auth token register3 wants.
    async fn install(&self, fid: &str) -> Result<String, String> {
        let body = j::json!({"fid": fid, "appId": APP_ID, "authVersion": "FIS_v2", "sdkVersion": "a:16.3.1"});
        let res = self
            .http
            .post(format!("https://firebaseinstallations.googleapis.com/v1/projects/{PROJECT_ID}/installations"))
            .header("X-Android-Package", PACKAGE)
            .header("X-Android-Cert", CERT_SHA1)
            .header("x-goog-api-key", API_KEY)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .map_err(|e| format!("Firebase installation: {}", net(&e)))?;
        let status = res.status().as_u16();
        let text = res.text().await.unwrap_or_default();
        if status != 200 {
            return Err(format!("Firebase installation failed (HTTP {status})"));
        }
        j::parse(&text).and_then(|v| j::s(j::path(&v, &["authToken", "token"]))).ok_or_else(|| "Firebase installation: no auth token".into())
    }

    /// Google check-in: a device id and its secret (both fixed64, kept as unsigned decimals).
    async fn checkin(&self) -> Result<(String, String), String> {
        let msg = checkin_request();
        let res = self
            .http
            .post("https://android.clients.google.com/checkin")
            .header("content-type", "application/x-protobuf")
            .body(msg)
            .send()
            .await
            .map_err(|e| format!("Google check-in: {}", net(&e)))?;
        let status = res.status().as_u16();
        let bytes = res.bytes().await.map_err(|e| format!("Google check-in: {}", net(&e)))?;
        if status != 200 {
            return Err(format!("Google check-in failed (HTTP {status})"));
        }
        parse_checkin(&bytes)
    }

    async fn register3(&self, fid: &str, fis: &str, android_id: &str, security_token: &str) -> Result<String, String> {
        let mut last = "no answer".to_string();
        for attempt in 1..=5u64 {
            let body = form(&[
                ("X-subtype", SENDER_ID), ("sender", SENDER_ID), ("X-app_ver", "741"), ("X-osv", "25"),
                ("X-cliv", "fiid-20.2.0"), ("X-gmsv", "201216023"), ("X-appid", fid), ("X-scope", "*"),
                ("X-Goog-Firebase-Installations-Auth", fis), ("X-gmp_app_id", APP_ID),
                ("X-firebase-app-name-hash", "R1dAH9Ui7M-ynoznwBdw01tLxhI"), ("X-Firebase-Client-Log-Type", "1"),
                ("app", PACKAGE), ("device", android_id), ("app_ver", "741"), ("gcm_ver", "201216023"),
                ("plat", "0"), ("cert", CERT_SHA1), ("target_ver", "28"),
            ]);
            let res = self
                .http
                .post("https://android.clients.google.com/c2dm/register3")
                .header("Authorization", format!("AidLogin {android_id}:{security_token}"))
                .header("app", PACKAGE)
                .header("gcm_ver", "201216023")
                .header("User-Agent", "Android-GCM/1.5")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(body)
                .send()
                .await;
            match res {
                Ok(r) => {
                    let text = r.text().await.unwrap_or_default();
                    if let Some(t) = text.lines().find_map(|l| l.strip_prefix("token=")) {
                        return Ok(t.trim().to_string());
                    }
                    // (An error answer is "Error=…": no secrets in it.)
                    last = text.chars().take(80).collect();
                }
                Err(e) => last = net(&e),
            }
            tokio::time::sleep(Duration::from_millis(1000 * attempt)).await;
        }
        Err(format!("GCM registration failed: {last}"))
    }
}

fn net(e: &reqwest::Error) -> String {
    // Without the URL (it can carry ids).
    let mut s = e.to_string();
    if let Some(u) = e.url() {
        s = s.replace(u.as_str(), "…");
    }
    s
}

pub(crate) fn new_fid() -> String {
    use base64::Engine;
    let mut b = [0u8; 17];
    rand::thread_rng().fill_bytes(&mut b);
    b[0] = 0x70 + (b[0] % 16);
    let s = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    s[..22].to_string()
}

pub(crate) fn checkin_request() -> Vec<u8> {
    ProtoWriter::new()
        .int(2, 0) // androidId
        .message(4, |w| {
            w.message(1, |b| {
                b.string(1, "google/razor/flo:5.0.1/LRX22C/1602158:user/release-keys")
                    .string(2, "flo")
                    .string(3, "google")
                    .string(4, "FLO-04.04")
                    .string(6, "android-google");
            })
            .int(2, 0); // lastCheckinMs
        })
        .string(6, "en")
        .int(7, 1234567890)
        .string(12, "GMT")
        .int(14, 3)
        .int(20, 0)
        .int(22, 0)
        .finish()
}

pub(crate) fn parse_checkin(b: &[u8]) -> Result<(String, String), String> {
    let m = ProtoMessage::parse(b).map_err(|e| format!("check-in: {e}"))?;
    let id = m.num(7).filter(|&v| v != 0).ok_or("check-in: no device id")?;
    let secret = m.num(8).filter(|&v| v != 0).ok_or("check-in: no secret")?;
    Ok((id.to_string(), secret.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fid_shape() {
        let f = new_fid();
        assert_eq!(f.len(), 22);
        // 0x70..0x7F in the first byte: base64 'c'..'f'.
        assert!(matches!(f.as_bytes()[0], b'c' | b'd' | b'e' | b'f'), "{f}");
    }

    #[test]
    fn checkin_round_trip() {
        let req = ProtoMessage::parse(&checkin_request()).unwrap();
        assert_eq!(req.num(2), Some(0));
        assert_eq!(req.message(4).and_then(|m| m.message(1)).and_then(|m| m.string(2)).as_deref(), Some("flo"));
        // An answer: fixed64 device id (field 7) and secret (field 8), unsigned.
        let mut ans = vec![(7 << 3) | 1];
        ans.extend_from_slice(&0xF000_0000_0000_0001u64.to_le_bytes());
        ans.push((8 << 3) | 1);
        ans.extend_from_slice(&42u64.to_le_bytes());
        let (id, secret) = parse_checkin(&ans).unwrap();
        assert_eq!(id, "17293822569102704641");
        assert_eq!(secret, "42");
        assert!(parse_checkin(&[]).is_err());
    }

    #[test]
    fn form_encoding() {
        assert_eq!(form(&[("X-scope", "*"), ("a b", "1:2/3")]), "X-scope=*&a+b=1%3A2%2F3");
    }

    #[test]
    fn creds_json() {
        let c = PushCreds { fid: "f".into(), android_id: "123456789".into(), security_token: "s".into(), fcm_token: "t".into(), created_at: 9 };
        assert_eq!(PushCreds::from_json(&c.to_json()), Some(c.clone()));
        assert!(!format!("{c:?}").contains("123456789"));
    }
}
