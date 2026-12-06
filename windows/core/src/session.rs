//! A cached eufy cloud session (Kotlin `Session.kt`): the auth token plus the ECDH session key it is bound to, and
//! the device identity it was issued for. Same JSON as the SDK's persisted session, so the Node server's
//! `.eufy-session.json` can be resumed as is. Contains secrets: never log it (its Debug masks them).

use serde_json::Value;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::api::SessionStore;
use crate::bytes::{mask, now_ms};
use crate::json as j;

#[derive(Clone, PartialEq)]
pub struct EufySession {
    pub user_id: String,
    pub account_user_id: String,
    pub auth_token: String,
    pub geo_key: Option<String>,
    pub region: String,
    pub country_code: String,
    pub estimated_domain: String,
    pub openudid: String,
    pub phone_model: String,
    pub media_user_agent: Option<String>,
    pub share_key: String,
    pub key_ident: String,
    /// Unix seconds; 0 = unknown.
    pub token_expires_at: i64,
    pub saved_at: i64,
    /// The client kind the token was issued to (`model-type` header); sessions without it (the Node server's) are PHONE.
    pub model_type: String,
}

impl std::fmt::Debug for EufySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EufySession(region={}, country={}, expires={}, token={})", self.region, self.country_code, self.token_expires_at, mask(Some(&self.auth_token)))
    }
}

impl EufySession {
    /// The SDK's `isSessionValid` (5-minute skew).
    pub fn is_usable(&self) -> bool {
        if self.auth_token.is_empty() || self.share_key.is_empty() || self.key_ident.is_empty() || self.account_user_id.is_empty() { return false; }
        self.token_expires_at <= 0 || now_ms() / 1000 < self.token_expires_at - 300
    }

    pub fn to_json_string(&self) -> String {
        j::json!({
            "userId": self.user_id, "accountUserId": self.account_user_id, "authToken": self.auth_token, "geoKey": self.geo_key,
            "region": self.region, "countryCode": self.country_code, "estimatedDomain": self.estimated_domain,
            "openudid": self.openudid, "phoneModel": self.phone_model, "mediaUserAgent": self.media_user_agent,
            "shareKey": self.share_key, "keyIdent": self.key_ident, "tokenExpiresAt": self.token_expires_at, "savedAt": self.saved_at,
            "modelType": self.model_type,
        }).to_string()
    }

    pub fn from_json(text: &str) -> Option<EufySession> {
        let v: Value = serde_json::from_str(text).ok()?;
        let s = |k: &str| j::s(v.get(k)).unwrap_or_default();
        Some(EufySession {
            user_id: s("userId"),
            account_user_id: j::s(v.get("accountUserId")).unwrap_or_else(|| s("userId")),
            auth_token: s("authToken"),
            geo_key: j::s(v.get("geoKey")),
            region: j::s(v.get("region")).unwrap_or_else(|| "us-pr".into()),
            country_code: j::s(v.get("countryCode")).unwrap_or_else(|| "US".into()),
            estimated_domain: s("estimatedDomain"),
            openudid: s("openudid"),
            phone_model: s("phoneModel"),
            media_user_agent: j::s(v.get("mediaUserAgent")),
            share_key: s("shareKey"),
            key_ident: s("keyIdent"),
            token_expires_at: j::l(v.get("tokenExpiresAt")).unwrap_or(0),
            saved_at: j::l(v.get("savedAt")).unwrap_or(0),
            model_type: j::s(v.get("modelType")).unwrap_or_else(|| "PHONE".into()),
        })
    }
}

pub(crate) fn load_session(store: &dyn SessionStore) -> Option<EufySession> { store.load().and_then(|t| EufySession::from_json(&t)) }

/// A [`SessionStore`] on a plain file (the probe reads the Node server's `.eufy-session.json` this way, read-only).
/// The app's store is DPAPI-encrypted; this one is for tools.
pub struct FileSessionStore { path: PathBuf, read_only: bool }

impl FileSessionStore {
    pub fn new(path: impl Into<PathBuf>, read_only: bool) -> FileSessionStore { FileSessionStore { path: path.into(), read_only } }
}

impl SessionStore for FileSessionStore {
    fn load(&self) -> Option<String> { std::fs::read_to_string(&self.path).ok() }
    fn save(&self, json: &str) {
        if self.read_only { return; }
        let tmp = self.path.with_extension("tmp");
        if std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::write(&self.path, json);
            let _ = std::fs::remove_file(&tmp);
        }
    }
    fn clear(&self) { if !self.read_only { let _ = std::fs::remove_file(&self.path); } }
}

/// Keeps the JSON in memory only.
#[derive(Default)]
pub struct MemorySessionStore(Mutex<Option<String>>);

impl MemorySessionStore {
    pub fn new(json: Option<String>) -> MemorySessionStore { MemorySessionStore(Mutex::new(json)) }
}

impl SessionStore for MemorySessionStore {
    fn load(&self) -> Option<String> { self.0.lock().unwrap().clone() }
    fn save(&self, json: &str) { *self.0.lock().unwrap() = Some(json.to_string()); }
    fn clear(&self) { *self.0.lock().unwrap() = None; }
}
