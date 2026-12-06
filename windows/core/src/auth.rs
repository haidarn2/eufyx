//! Sign-in state on top of the cloud client (Kotlin `DirectAuth.kt`). [`Auth::resume`] adopts a stored session (same
//! JSON as the Node server's `.eufy-session.json`) with no network; `sign_in` / `captcha` / `verify` run the SDK's
//! password login (estimate_domain → key exchange → /passport/login with the ECDH-encrypted password, captcha
//! 100032/100033, emailed code) and save the new session through the store. A [`crate::Backend`] built on the same
//! store picks the session up. Async methods run on Auth's own small runtime and can be awaited from anywhere.

use std::sync::{Arc, Mutex};

use crate::api::{AuthState, SessionStore};
use crate::cloud::{EufyCloud, LoginResult};
use crate::session::load_session;
use crate::Log;

#[derive(Default)]
struct Pending { email: Option<String>, password: Option<String>, country: String, captcha_id: Option<String> }

pub struct Auth {
    store: Arc<dyn SessionStore>,
    cloud: Arc<EufyCloud>,
    log: Log,
    p: Arc<Mutex<Pending>>,
    rt: Mutex<Option<tokio::runtime::Runtime>>,
    handle: tokio::runtime::Handle,
}

impl Auth {
    pub fn new(store: Arc<dyn SessionStore>, log: Log) -> Auth {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("eufy-auth").enable_all().build().expect("tokio runtime");
        let handle = rt.handle().clone();
        Auth { cloud: Arc::new(EufyCloud::new(store.clone(), log.clone())), store, log, p: Arc::new(Mutex::new(Pending { country: "US".into(), ..Default::default() })), rt: Mutex::new(Some(rt)), handle }
    }

    /// Which client slot a password sign-in takes ("PHONE" | "PAD" | "WEB"; default "PAD", the tablet slot). Call before
    /// [`Auth::sign_in`]. (Addition to the contract, for the Windows app's web-portal slot.)
    pub fn set_sign_in_model(&self, model_type: &str) { self.cloud.set_login_model(model_type); }

    /// From a saved session if there is one (no network sign-in).
    pub async fn resume(&self) -> AuthState {
        match load_session(self.store.as_ref()) {
            Some(s) if s.is_usable() => AuthState::SignedIn { email: self.p.lock().unwrap().email.clone() },
            _ => AuthState::SignedOut,
        }
    }

    pub async fn sign_in(&self, email: &str, password: &str, country: &str) -> AuthState {
        {
            let mut p = self.p.lock().unwrap();
            p.email = Some(email.to_string());
            p.password = Some(password.to_string());
            p.country = country.to_uppercase();
        }
        self.step(None, None).await
    }

    pub async fn captcha(&self, answer: &str) -> AuthState {
        if self.p.lock().unwrap().email.is_none() { return AuthState::Failed("sign in first".into()); }
        self.step(Some(answer.to_string()), None).await
    }

    pub async fn verify(&self, code: &str) -> AuthState {
        if self.p.lock().unwrap().email.is_none() { return AuthState::Failed("sign in first".into()); }
        self.step(None, Some(code.to_string())).await
    }

    pub async fn sign_out(&self) {
        self.p.lock().unwrap().password = None;
        self.cloud.clear_session();
    }

    async fn step(&self, answer: Option<String>, code: Option<String>) -> AuthState {
        let (cloud, p, log) = (self.cloud.clone(), self.p.clone(), self.log.clone());
        let r = self.handle.spawn(async move {
            let (email, password, country, captcha_id) = {
                let p = p.lock().unwrap();
                (p.email.clone().unwrap_or_default(), p.password.clone().unwrap_or_default(), p.country.clone(), p.captcha_id.clone())
            };
            let cap = if answer.is_some() { captcha_id } else { None };
            match cloud.login(&email, &password, &country, cap.as_deref(), answer.as_deref(), code.as_deref()).await {
                Ok(LoginResult::Ok) => { p.lock().unwrap().password = None; AuthState::SignedIn { email: Some(email) } }
                Ok(LoginResult::Captcha { captcha_id, image_data_url, retry }) => {
                    p.lock().unwrap().captcha_id = Some(captcha_id);
                    let img = image_data_url.map(|u| u.split_once("base64,").map(|(_, b)| b.to_string()).unwrap_or(u))
                        .and_then(|b| crate::bytes::base64_lenient(&b)).unwrap_or_default();
                    AuthState::NeedCaptcha { image: img, retry }
                }
                Ok(LoginResult::TwoFactor) => AuthState::NeedCode { method: Some("email".into()) },
                Err(e) => { log(&format!("[auth] sign-in failed: {}", e.msg)); AuthState::Failed(e.msg) }
            }
        }).await;
        r.unwrap_or_else(|e| AuthState::Failed(format!("sign-in task failed: {e}")))
    }
}

impl Drop for Auth {
    fn drop(&mut self) { if let Some(rt) = self.rt.lock().unwrap().take() { rt.shutdown_background(); } }
}
