//! The eufy "mega" cloud (Kotlin `Cloud.kt`, SDK `MegaHttpClient`): ECDH-keyed, signed and AES-encrypted JSON POSTs.
//! Headers, `post_signed` (body encryption, signature, content-type fallback, one key re-exchange on "identity
//! error" 4404), the device list, DSK keys, cipher keys, and the password login (never run implicitly).

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::api::{Error, SessionStore};
use crate::bytes::{b64, b64_decode, hex, now_ms, unhex};
use crate::crypto;
use crate::json as j;
use crate::session::{load_session, EufySession};
use crate::Log;

pub(crate) const APP_VERSION: &str = "6.0.41_26142";
const EUFY_MEGA_LOCAL_KEY_HEX: &str = "2500a7d5617812f9d52515b2c8f20a3d";
const EUFYLIFE_LOCAL_KEY_HEX: &str = "118c12c81e211149304bd70a0c071d01";
const SERVER_STATIC_PUBLIC_KEY_HEX: &str =
    "04c5c00c4f8d1197cc7c3167c52bf7acb054d722f0ef08dcd7e0883236e0d72a3868d9750cb47fa4619248f3d83f0f662671dadc6e2d31c2f41db0161651c7c076";

/// A cloud failure with eufy's code / HTTP status (for the login's captcha branch); `expired`: the token was rejected.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct CloudError { pub msg: String, pub code: Option<i64>, pub status: u16, pub expired: bool }

impl CloudError {
    fn other(msg: impl Into<String>) -> CloudError { CloudError { msg: msg.into(), code: None, status: 0, expired: false } }
    fn expired(msg: impl Into<String>) -> CloudError { CloudError { msg: msg.into(), code: None, status: 0, expired: true } }
}

impl From<CloudError> for Error {
    fn from(e: CloudError) -> Error { if e.expired { Error::SessionExpired(e.msg) } else { Error::Other(e.msg) } }
}

type CResult<T> = std::result::Result<T, CloudError>;

pub(crate) enum LoginResult {
    Ok,
    Captcha { captcha_id: String, image_data_url: Option<String>, retry: bool },
    TwoFactor,
}

#[derive(Clone)]
struct KeyEntry { key_ident: String, share_key: String, created_at: i64 }

impl KeyEntry {
    fn new(key_ident: String, share_key: String) -> KeyEntry { KeyEntry { key_ident, share_key, created_at: now_ms() } }
    fn fresh(&self) -> bool { now_ms() - self.created_at < 12 * 3600_000 }
}

#[derive(Default)]
struct State {
    held: Option<EufySession>,
    mega_key: Option<KeyEntry>,
    host_keys: HashMap<String, KeyEntry>,
    content_type_by_host: HashMap<String, String>,
    pending_captcha_id: Option<String>,
    login_region: Option<String>,
    /// The client kind a fresh password sign-in registers as (`model-type`): None = "PAD" (the tablet slot).
    login_model: Option<String>,
}

pub(crate) struct EufyCloud {
    store: Arc<dyn SessionStore>,
    log: Log,
    http: reqwest::Client,
    st: Mutex<State>,
    /// Serialises key exchanges (Kotlin held a lock across the HTTP call).
    key_lock: tokio::sync::Mutex<()>,
}

struct HttpReply { status: u16, json: Option<Value>, text: String }

impl EufyCloud {
    pub fn new(store: Arc<dyn SessionStore>, log: Log) -> EufyCloud {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(25))
            .build()
            .expect("http client");
        let held = load_session(store.as_ref());
        let mega_key = held.as_ref().map(|s| KeyEntry::new(s.key_ident.clone(), s.share_key.clone()));
        EufyCloud { store, log, http, st: Mutex::new(State { held, mega_key, ..Default::default() }), key_lock: tokio::sync::Mutex::new(()) }
    }

    /// The session in use; re-read from the store while none is held (e.g. after a sign-in elsewhere).
    pub fn session(&self) -> Option<EufySession> {
        let mut st = self.st.lock().unwrap();
        if st.held.is_none() {
            if let Some(s) = load_session(self.store.as_ref()) {
                st.mega_key = Some(KeyEntry::new(s.key_ident.clone(), s.share_key.clone()));
                st.held = Some(s);
            }
        }
        st.held.clone()
    }

    fn set_session(&self, s: Option<EufySession>) { self.st.lock().unwrap().held = s; }

    pub fn clear_session(&self) {
        let mut st = self.st.lock().unwrap();
        st.held = None;
        st.mega_key = None;
        st.host_keys.clear();
        drop(st);
        self.store.clear();
    }

    /// The client kind ("PHONE" | "PAD" | "WEB") the next password sign-in registers as. eufy allows 2 phones + 1 tablet
    /// + 1 web portal per account; the Android app takes the tablet slot, the Windows app the web-portal one.
    pub fn set_login_model(&self, model_type: &str) { self.st.lock().unwrap().login_model = Some(model_type.to_string()); }

    pub fn logged_in(&self) -> bool { self.session().map(|s| s.is_usable()).unwrap_or(false) }

    fn region(&self) -> String { self.session().map(|s| s.region).unwrap_or_else(|| "us-pr".into()) }

    fn base_headers(s: Option<&EufySession>, country: Option<&str>) -> Vec<(&'static str, String)> {
        let country = country.map(str::to_string).or_else(|| s.map(|s| s.country_code.clone())).unwrap_or_else(|| "US".into());
        let model = s.map(|s| s.phone_model.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| "SM-S918B".into());
        let v = APP_VERSION.to_string();
        vec![
            ("app-name", "eufy_mega".into()), ("app-version", v.clone()), ("app_version", v),
            ("os-type", "android".into()), ("os_type", "android".into()), ("os-version", "36".into()), ("os_version", "36".into()),
            ("phone-model", model.clone()), ("phone_model", model), ("model-type", s.map(|s| s.model_type.clone()).unwrap_or_else(|| "PHONE".into())),
            ("country", country.clone()), ("ab_code", country), ("openudid", s.map(|s| s.openudid.clone()).unwrap_or_default()),
            ("language", "en".into()), ("test-flag", "false".into()), ("user-agent", "ktor-client".into()),
            ("accept", "application/json".into()), ("accept-charset", "UTF-8".into()),
        ]
    }

    fn auth_headers(s: &EufySession) -> Vec<(&'static str, String)> {
        let uid = if s.account_user_id.is_empty() { &s.user_id } else { &s.account_user_id };
        vec![("x-auth-token", s.auth_token.clone()), ("authorization", s.auth_token.clone()), ("gtoken", crypto::md5_hex(uid))]
    }

    async fn http_post(&self, url: &str, body: String, headers: &[(&str, String)], content_type: &str) -> CResult<HttpReply> {
        let mut req = self.http.post(url).header("content-type", content_type).body(body);
        for (k, v) in headers { if !k.eq_ignore_ascii_case("content-type") { req = req.header(*k, v.as_str()); } }
        let res = req.send().await.map_err(|e| CloudError::other(format!("network: {}", scrub_url(&e.to_string()))))?;
        let status = res.status().as_u16();
        let text = res.text().await.map_err(|e| CloudError::other(format!("network: {}", scrub_url(&e.to_string()))))?;
        let json = if text.is_empty() { None } else { j::parse(&text) };
        Ok(HttpReply { status, json, text })
    }

    // ---- key exchange ---------------------------------------------------------------------------

    async fn exchange_key(&self, host: &str, eufylife: bool) -> CResult<KeyEntry> {
        let local_hex = if eufylife { EUFYLIFE_LOCAL_KEY_HEX } else { EUFY_MEGA_LOCAL_KEY_HEX };
        let local_key = unhex(local_hex);
        let ec = crypto::EcPair::generate();
        let iv = crypto::random_bytes(16);
        let mut blob = iv.clone();
        blob.extend_from_slice(&crypto::aes_cbc_encrypt(&local_key, &iv, hex(&ec.public_uncompressed()).as_bytes(), true));
        let enc_pub = b64(&blob);
        let ts = (now_ms() / 1000).to_string();
        let once = hex(&crypto::random_bytes(16));
        let key_ident = hex(&crypto::random_bytes(16));
        let sig = hex(&crypto::hmac_sha256(local_hex.as_bytes(), &[format!("{ts}+{once}+{enc_pub}").as_bytes()]));
        let s = self.session();
        let mut headers = Self::base_headers(s.as_ref(), None);
        headers.extend([
            ("x-encryption-info", "algo_ecdh".to_string()), ("x-replay-info", "replay".into()), ("x-key-ident", key_ident.clone()),
            ("x-request-ts", ts), ("x-request-once", once), ("x-signature", sig),
        ]);
        if let Some(s) = &s { headers.extend(Self::auth_headers(s)); }
        let path = if eufylife { "/v3/openapi/oauth/key/exchange" } else { "/openapi/oauth/key/exchange" };
        let res = self.http_post(&format!("https://{host}{path}"), j::json!({"client_public_key": enc_pub}).to_string(), &headers, "application/json").await?;
        let code = res.json.as_ref().and_then(|v| j::l(v.get("code")));
        let spk = res.json.as_ref().and_then(|v| j::s(j::path(v, &["data", "server_public_key"])));
        let (200, Some(0), Some(spk)) = (res.status, code, spk) else {
            let msg = res.json.as_ref().and_then(|v| j::s(v.get("msg"))).unwrap_or_default();
            return Err(CloudError { msg: format!("key/exchange failed ({}/{:?}): {}", res.status, code, scrub(&msg)), code, status: res.status, expired: false });
        };
        let blob = b64_decode(&spk).ok_or_else(|| CloudError::other("key/exchange: bad server key"))?;
        if blob.len() < 32 { return Err(CloudError::other("key/exchange: short server key")); }
        let server_pub_hex = crypto::aes_cbc_decrypt(&local_key, &blob[..16], &blob[16..], true).ok_or_else(|| CloudError::other("key/exchange: undecryptable server key"))?;
        let peer = crypto::ec_public(&unhex(&String::from_utf8_lossy(&server_pub_hex))).ok_or_else(|| CloudError::other("key/exchange: bad server point"))?;
        let shared = crypto::ecdh(&ec.secret, &peer);
        let share_key = hex(&shared)[..32].to_string();
        Ok(KeyEntry::new(key_ident, share_key))
    }

    async fn key_for(&self, host: &str) -> CResult<KeyEntry> {
        let eufylife = host.ends_with(".eufylife.com");
        let cached = {
            let st = self.st.lock().unwrap();
            if eufylife { st.host_keys.get(host).cloned() } else { st.mega_key.clone() }
        };
        if let Some(k) = cached.filter(KeyEntry::fresh) { return Ok(k); }
        let _g = self.key_lock.lock().await;
        let cached = {
            let st = self.st.lock().unwrap();
            if eufylife { st.host_keys.get(host).cloned() } else { st.mega_key.clone() }
        };
        if let Some(k) = cached.filter(KeyEntry::fresh) { return Ok(k); }
        if !eufylife {
            let k = self.exchange_key(&format!("app-openapi-{}.eufy.com", self.region()), false).await?;
            let mut st = self.st.lock().unwrap();
            st.mega_key = Some(k.clone());
            if let Some(s) = st.held.as_mut() {
                s.share_key = k.share_key.clone();
                s.key_ident = k.key_ident.clone();
                s.saved_at = now_ms();
                let json = s.to_json_string();
                drop(st);
                self.store.save(&json);
            }
            Ok(k)
        } else {
            let k = self.exchange_key(host, true).await?;
            self.st.lock().unwrap().host_keys.insert(host.to_string(), k.clone());
            Ok(k)
        }
    }

    fn drop_key(&self, host: &str, entry: &KeyEntry) {
        let mut st = self.st.lock().unwrap();
        if host.ends_with(".eufylife.com") {
            if st.host_keys.get(host).map(|k| k.key_ident == entry.key_ident).unwrap_or(false) { st.host_keys.remove(host); }
        } else if st.mega_key.as_ref().map(|k| k.key_ident == entry.key_ident).unwrap_or(false) {
            st.mega_key = None;
        }
    }

    // ---- signed, encrypted POST -----------------------------------------------------------------

    fn encrypt_body(plain: &str, share_key: &str) -> String {
        let iv = crypto::random_bytes(16);
        let mut k = unhex(share_key);
        k.resize(16, 0);
        let mut out = iv.clone();
        out.extend_from_slice(&crypto::aes_cbc_encrypt(&k, &iv, plain.as_bytes(), true));
        b64(&out)
    }

    fn decrypt_body(b64s: &str, share_key: &str) -> Option<String> {
        let raw = b64_decode(b64s)?;
        if raw.len() < 32 { return None; }
        let mut k = unhex(share_key);
        k.resize(16, 0);
        crypto::aes_cbc_decrypt(&k, &raw[..16], &raw[16..], true).map(|p| String::from_utf8_lossy(&p).into_owned())
    }

    async fn post_signed(&self, host: &str, path: &str, body: &Value, authed: bool, extra: &[(&'static str, String)]) -> CResult<Value> {
        let mut retried = false;
        loop {
            let entry = self.key_for(host).await?;
            let s = self.session();
            if authed && s.is_none() { return Err(CloudError::expired("not logged in")); }
            let enc_body = Self::encrypt_body(&body.to_string(), &entry.share_key);
            let wants_text = path.contains("/passport/") || host.ends_with(".eufylife.com");
            let preferred = self.st.lock().unwrap().content_type_by_host.get(host).cloned()
                .unwrap_or_else(|| if wants_text { "text/plain".into() } else { "application/json".into() });
            let order = if preferred == "text/plain" { ["text/plain", "application/json"] } else { ["application/json", "text/plain"] };
            let (mut last_code, mut last_status, mut last_msg) = (None, 0u16, String::new());
            for ct in order {
                let ts = (now_ms() / 1000).to_string();
                let once = hex(&crypto::random_bytes(16));
                let sk = &entry.share_key[..entry.share_key.len().min(32)];
                let sig = hex(&crypto::hmac_sha256(sk.as_bytes(), &[format!("{ts}+{once}+{enc_body}").as_bytes()]));
                let mut headers = Self::base_headers(s.as_ref(), None);
                headers.extend([
                    ("x-encryption-info", "algo_ecdh".to_string()), ("x-key-ident", entry.key_ident.clone()), ("x-request-ts", ts),
                    ("x-request-once", once), ("x-signature", sig), ("x-replay-info", "replay".into()),
                ]);
                headers.extend(extra.iter().cloned());
                if authed { if let Some(s) = &s { headers.extend(Self::auth_headers(s)); } }
                let res = self.http_post(&format!("https://{host}{path}"), enc_body.clone(), &headers, ct).await?;
                let code = res.json.as_ref().and_then(|v| j::l(v.get("code")));
                if res.status == 200 && code == Some(0) {
                    self.st.lock().unwrap().content_type_by_host.insert(host.to_string(), ct.to_string());
                    let data = res.json.as_ref().and_then(|v| v.get("data")).cloned().unwrap_or(Value::Null);
                    if let Value::String(enc) = &data {
                        if !enc.is_empty() {
                            if let Some(pt) = Self::decrypt_body(enc, &entry.share_key) {
                                return Ok(j::parse(&pt).unwrap_or(Value::String(pt)));
                            }
                        }
                    }
                    return Ok(data);
                }
                last_code = code;
                last_status = res.status;
                last_msg = res.json.as_ref().and_then(|v| j::s(v.get("msg"))).unwrap_or_else(|| res.text.chars().take(200).collect());
                let retryable = (res.status == 403 && code == Some(4416)) || code == Some(10000) || res.status == 400;
                if !retryable { break; }
            }
            let identity_error = authed && (last_code == Some(4404) || last_msg.to_lowercase().contains("identity error"));
            if identity_error && !retried {
                (self.log)("[cloud] identity error: re-exchanging the session key");
                self.drop_key(host, &entry);
                retried = true;
                continue;
            }
            let token_rejected = authed && ((identity_error && retried) || (last_status == 401 && is_token_rejection(last_code, &last_msg)));
            let msg = format!("{path} failed ({last_status}/{}): {}", last_code.map(|c| c.to_string()).unwrap_or_else(|| "null".into()), scrub(&last_msg));
            return Err(CloudError { msg, code: last_code, status: last_status, expired: token_rejected });
        }
    }

    pub async fn post(&self, service: &str, path: &str, body: &Value) -> CResult<Value> {
        self.post_signed(&format!("app-{service}-{}.eufy.com", self.region()), path, body, true, &[]).await
    }

    fn security_app_host(&self) -> String {
        let region = self.region();
        let shard = region.split('-').next().unwrap_or("us");
        if shard == "us" { "security-app.eufylife.com".into() } else { format!("security-app-{shard}.eufylife.com") }
    }

    // ---- data -----------------------------------------------------------------------------------

    /// Raw device records across all houses (`get_devs_list` entries).
    pub async fn device_records(&self) -> CResult<Vec<Value>> {
        if self.session().is_none() { return Err(CloudError::expired("no eufy session (log in first)")); }
        let mut bodies = vec![j::json!({})];
        match self.post("house", "/app/house/get_house_list", &j::json!({})).await {
            Ok(houses) => {
                for h in j::arr(houses.get("house_infos")).cloned().unwrap_or_default() {
                    if let Some(id) = h.get("house_id") { bodies.push(j::json!({"house_id": id})); }
                }
            }
            Err(e) if e.expired => return Err(e),
            Err(e) => (self.log)(&format!("[cloud] house list: {}", e.msg)),
        }
        let mut seen: Vec<(String, Value)> = Vec::new();
        let mut last_err = None;
        for b in &bodies {
            match self.post("house", "/app/house/get_devs_list", b).await {
                Ok(res) => {
                    for d in j::arr(res.get("devices")).cloned().unwrap_or_default() {
                        let Some(sn) = j::s(d.get("device_sn")) else { continue };
                        if let Some(slot) = seen.iter_mut().find(|(k, _)| *k == sn) { slot.1 = d; } else { seen.push((sn, d)); }
                    }
                }
                Err(e) if e.expired => return Err(e),
                Err(e) => { (self.log)(&format!("[cloud] devs list: {}", e.msg)); last_err = Some(e); }
            }
        }
        if seen.is_empty() { if let Some(e) = last_err { return Err(e); } }
        Ok(seen.into_iter().map(|(_, v)| v).collect())
    }

    /// The station's DSK key (SDK `getDskKeys`) and when it expires (epoch ms), for connecting from outside the LAN.
    pub async fn dsk_key(&self, station_sn: &str, category: Option<&str>) -> CResult<Option<(String, Option<i64>)>> {
        let out = self.post("devicerelation", "/app/devicerelation/get_dsk_keys", &j::json!({
            "device_dsks": [{"invalid_dsk": "", "device_sn": station_sn, "category": category.unwrap_or("eufy_security")}],
            "invalid_dsks": {station_sn: ""},
            "station_sns": [station_sn],
        })).await?;
        let list = j::arr(out.get("device_dsks")).or_else(|| out.as_array());
        let Some(row) = list.and_then(|l| l.iter().find(|r| j::sr(r.get("device_sn")) == Some(station_sn))) else { return Ok(None) };
        let Some(key) = j::s(row.get("dsk_key")).filter(|k| !k.is_empty()) else { return Ok(None) };
        let exp = j::d(row.get("expiration")).map(|e| e as i64).map(|e| if e < 100_000_000_000 { e * 1000 } else { e });
        Ok(Some((key, exp)))
    }

    /// `[{cipher_id, ecc_private_key, private_key}]` for a station's cipher ids.
    pub async fn ciphers(&self, cipher_ids: &[i32], user_id: &str, station_sn: &str) -> CResult<Vec<Value>> {
        let host = self.security_app_host();
        let out = self.post_signed(&host, "/v3/app/cipher/get_ciphers", &j::json!({"cipher_ids": cipher_ids, "user_id": user_id, "station_sn": station_sn}), true, &[]).await?;
        let list = out.as_array().or_else(|| j::arr(out.get("ciphers"))).or_else(|| j::arr(out.get("data")));
        Ok(list.map(|l| l.iter().filter(|v| v.is_object()).cloned().collect()).unwrap_or_default())
    }

    /// Store device params in eufy's cloud copy, as the eufy app does after a setting write the device accepted (the
    /// plugins' `update: {needUpdate, cmd, paramValue}`); without it the cloud hands the old value back to the camera
    /// when it next restarts. THIS WRITES TO THE ACCOUNT: only after a setting change the user made, never from a
    /// probe or test.
    pub async fn upload_devs_params(&self, device_sn: &str, station_sn: &str, params: &[CloudParam]) -> CResult<()> {
        let host = self.security_app_host();
        self.post_signed(&host, PARAM_UPLOAD_PATH, &param_upload_body(device_sn, station_sn, params), true, &[]).await.map(|_| ())
    }

    /// Give eufy the push token to send this sign-in's event pushes to (Kotlin `registerPushToken`; eufy keeps one per
    /// sign-in, the latest wins). Sent again on each start, as the eufy app does.
    pub async fn register_push_token(&self, token: &str) -> CResult<()> {
        let region = self.region();
        self.post_signed(&format!("app-push-{region}.eufy.com"), "/app/push/register_push_token",
            &j::json!({"is_notification_enable": true, "token": token, "voip_token": ""}), true, &[]).await?;
        let host = self.security_app_host();
        self.post_signed(&host, "/v1/apppush/register_push_token",
            &j::json!({"is_notification_enable": true, "token": token, "transaction": now_ms().to_string()}), true, &[]).await?;
        let _ = self.post_signed(&host, "/v1/app/review/app_push_check",
            &j::json!({"app_type": "eufySecurity", "transaction": now_ms().to_string()}), true, &[]).await;
        Ok(())
    }

    /// Download a push picture (only from eufy's media hosts), with the session's headers. None when refused.
    pub async fn download_media(&self, url: &str) -> Option<Vec<u8>> {
        let s = self.session()?;
        let u = reqwest::Url::parse(url).ok()?;
        let host = u.host_str()?.to_string();
        let ok_host = regex_lite::Regex::new(r"^security-app(-(eu|ie))?\.eufylife\.com$").ok()?.is_match(&host)
            || regex_lite::Regex::new(r"^zhixin-security-[a-z0-9-]+\.s3(\.[a-z0-9-]+)?\.amazonaws\.com$").ok()?.is_match(&host);
        if u.scheme() != "https" || !ok_host { return None; }
        let mut req = self.http.get(u);
        // The session's token goes only to eufy's own hosts; the S3 links are presigned and need none.
        if host.ends_with(".eufylife.com") {
            let uid = if s.account_user_id.is_empty() { &s.user_id } else { &s.account_user_id };
            req = req.header("x-auth-token", s.auth_token.as_str()).header("gtoken", crypto::md5_hex(uid))
                .header("app-name", "eufy_mega").header("model-type", "PHONE");
        }
        let res = req.send().await.ok()?;
        if !res.status().is_success() { return None; }
        let b = res.bytes().await.ok()?;
        if b.len() > 10 * 1024 * 1024 { None } else { Some(b.to_vec()) }
    }

    // ---- password login (ported for completeness; never run implicitly) -------------------------

    pub async fn login(&self, email: &str, password: &str, country: &str, captcha_id: Option<&str>, answer: Option<&str>, verify_code: Option<&str>) -> CResult<LoginResult> {
        let cc = country.to_uppercase();
        let region = self.st.lock().unwrap().login_region.clone();
        let region = match region {
            Some(r) => r,
            None => {
                let res = self.http_post("https://mega-us-pr.eufy.com/passport/estimate_domain", j::json!({"ab": cc.to_lowercase(), "mode": 1}).to_string(), &Self::base_headers(None, Some(&cc)), "application/json").await?;
                let domain = res.json.as_ref().and_then(|v| j::s(j::path(v, &["data", "domain"]))).unwrap_or_default();
                let r = if domain.contains("-eu-") { "eu-pr" } else { "us-pr" }.to_string();
                self.st.lock().unwrap().login_region = Some(r.clone());
                r
            }
        };
        // A provisional identity; a first step always starts a fresh one with a random device id (not the SDK's
        // md5(email), which other SDK clients share) on the tablet slot.
        let first_step = captcha_id.is_none() && answer.is_none() && verify_code.is_none();
        let login_model = self.st.lock().unwrap().login_model.clone().unwrap_or_else(|| "PAD".into());
        let identity = self.session().filter(|_| !first_step).unwrap_or_else(|| EufySession {
            user_id: String::new(), account_user_id: String::new(), auth_token: String::new(), geo_key: None, region: region.clone(),
            country_code: cc.clone(), estimated_domain: format!("mega-{region}.eufy.com"), openudid: hex(&crypto::random_bytes(8)),
            phone_model: "SM-X910".into(), media_user_agent: None, share_key: String::new(), key_ident: String::new(), token_expires_at: 0,
            saved_at: now_ms(), model_type: login_model,
        });
        self.set_session(Some(EufySession { region: region.clone(), ..identity }));
        let ec = crypto::EcPair::generate();
        let server = crypto::ec_public(&unhex(SERVER_STATIC_PUBLIC_KEY_HEX)).ok_or_else(|| CloudError::other("bad server key"))?;
        let shared = crypto::ecdh(&ec.secret, &server);
        let enc_pw = b64(&crypto::aes_cbc_encrypt(&shared, &shared[..16], password.as_bytes(), true));
        let pending = self.st.lock().unwrap().pending_captcha_id.clone();
        let body = j::json!({
            "email": email, "password": enc_pw, "ab": cc,
            "client_secret_info": {"public_key": hex(&ec.public_uncompressed())},
            "answer": answer.unwrap_or(""), "captcha_id": captcha_id.map(str::to_string).or(if answer.is_some() { pending } else { None }).unwrap_or_default(),
            "verify_code": verify_code.unwrap_or(""), "login_id": "",
        });
        let host = format!("app-passport-{region}.eufy.com");
        let res = match self.post_signed(&host, "/passport/login", &body, verify_code.is_some(), &[]).await {
            Ok(r) => r,
            Err(e) if e.code == Some(100032) || e.code == Some(100033) => {
                let cap = self.post_signed(&host, "/passport/generate/captcha", &j::json!({}), false, &[]).await?;
                let id = j::s(cap.get("captcha_id"));
                self.st.lock().unwrap().pending_captcha_id = id.clone();
                return Ok(LoginResult::Captcha { captcha_id: id.unwrap_or_default(), image_data_url: j::s(cap.get("item")), retry: e.code == Some(100033) });
            }
            Err(e) => return Err(e),
        };
        let user_id = j::s(res.get("ap_cloud_user_id")).or_else(|| j::s(res.get("user_id"))).ok_or_else(|| CloudError::other("login returned no session"))?;
        let token = j::s(res.get("auth_token")).or_else(|| j::s(res.get("token"))).ok_or_else(|| CloudError::other("login returned no token"))?;
        let mut s = self.session().ok_or_else(|| CloudError::other("login lost its identity"))?;
        s.account_user_id = j::s(res.get("user_id")).unwrap_or_else(|| user_id.clone());
        s.user_id = user_id;
        s.auth_token = token;
        s.geo_key = j::s(res.get("geo_key"));
        s.token_expires_at = j::l(res.get("token_expires_at")).unwrap_or(0);
        s.saved_at = now_ms();
        self.set_session(Some(s.clone()));
        let fa = j::path(&res, &["fa_info", "info"]);
        let two_factor = fa.map(|v| !v.is_null() && j::s(Some(v)).as_deref() != Some("")).unwrap_or(false) && verify_code.is_none();
        if two_factor {
            self.post_signed(&format!("app-push-{region}.eufy.com"), "/app/sendmsg/verify_code", &j::json!({"biz_type": 1004, "message_type": 2, "transaction": now_ms().to_string()}), true, &[]).await?;
            return Ok(LoginResult::TwoFactor);
        }
        // SDK: a fresh (authed) key exchange once the token is issued, then persist.
        self.st.lock().unwrap().mega_key = None;
        let k = self.key_for(&format!("app-openapi-{region}.eufy.com")).await?;
        s.share_key = k.share_key;
        s.key_ident = k.key_ident;
        self.set_session(Some(s.clone()));
        self.store.save(&s.to_json_string());
        Ok(LoginResult::Ok)
    }
}

/// One setting as eufy's cloud keeps it: the param type and its value as text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CloudParam { pub ty: i32, pub value: String }

pub(crate) const PARAM_UPLOAD_PATH: &str = "/v3/app/upload_devs_params";

/// `{device_sn, station_sn, params: [{param_type, param_value}]}`; values are text, as the cloud stores them.
pub(crate) fn param_upload_body(device_sn: &str, station_sn: &str, params: &[CloudParam]) -> Value {
    j::json!({
        "device_sn": device_sn, "station_sn": station_sn,
        "params": params.iter().map(|p| j::json!({"param_type": p.ty, "param_value": p.value})).collect::<Vec<_>>(),
    })
}

fn is_token_rejection(code: Option<i64>, msg: &str) -> bool {
    if code == Some(26084) { return true; }
    let re = regex_lite::Regex::new(r"(?i)user_id is empty|invalid[^,]*\btoken\b|\btoken\b[^,]*(expired|error|not exist)|kicked|(?:\btoken\b|\bsession\b)[^,]*does not exist|unauthor").unwrap();
    re.is_match(msg)
}

/// Long hex runs (tokens, ids) masked in messages.
pub(crate) fn scrub(msg: &str) -> String {
    regex_lite::Regex::new(r"[A-Fa-f0-9]{24,}").unwrap().replace_all(msg, "***").into_owned()
}

/// URLs in reqwest errors carry hosts only, but mask long hex anyway.
fn scrub_url(msg: &str) -> String { scrub(msg) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn param_upload_body_shape() {
        let body = param_upload_body("T8172X", "T8030X", &[CloudParam { ty: 1277, value: "2".into() }]);
        assert_eq!(body.to_string(), "{\"device_sn\":\"T8172X\",\"station_sn\":\"T8030X\",\"params\":[{\"param_type\":1277,\"param_value\":\"2\"}]}");
        assert_eq!(PARAM_UPLOAD_PATH, "/v3/app/upload_devs_params");
    }

    #[test]
    fn scrubbing() {
        assert_eq!(scrub("token 0123456789abcdef0123456789abcdef bad"), "token *** bad");
        assert!(is_token_rejection(None, "token expired"));
        assert!(!is_token_rejection(None, "something else"));
    }
}
