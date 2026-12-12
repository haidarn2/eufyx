//! Where the app keeps things, and the signed-in session (encrypted for this user: DPAPI on Windows, AES-GCM with a
//! key in the login Keychain on macOS, see `mac/keychain.rs`).
//!
//! - %APPDATA%\eufyX (macOS: ~/Library/Application Support/eufyX): session.bin, remote-keys.bin (encrypted),
//!   settings.json
//! - %LOCALAPPDATA%\eufyX\cache (macOS: ~/Library/Caches/eufyX): the home screen as last seen (devices, card pictures)
//!   and event pictures
//!
//! Test hook: with `EUFYX_IMPORT_SESSION=<path>` and no stored session, that plain session file (the Node server's
//! `.eufy-session.json` format) is taken in once: read only, never modified.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use eufy_core::SessionStore;
#[cfg(windows)]
use windows::Win32::Foundation::{LocalFree, HLOCAL};
#[cfg(windows)]
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir())
}

fn made(d: PathBuf) -> PathBuf {
    let _ = std::fs::create_dir_all(&d);
    d
}

/// %APPDATA%\eufyX (roaming: settings and the session).
#[cfg(windows)]
pub fn data_dir() -> PathBuf { made(env_dir("APPDATA").join("eufyX")) }

/// %LOCALAPPDATA%\eufyX\cache (pictures; safe to delete).
#[cfg(windows)]
pub fn cache_dir() -> PathBuf { made(env_dir("LOCALAPPDATA").join("eufyX").join("cache")) }

/// %LOCALAPPDATA%\eufyX (logs, when enabled).
#[cfg(windows)]
pub fn local_dir() -> PathBuf { made(env_dir("LOCALAPPDATA").join("eufyX")) }

/// ~/Library/Application Support/eufyX (settings and the session).
#[cfg(target_os = "macos")]
pub fn data_dir() -> PathBuf { made(env_dir("HOME").join("Library/Application Support/eufyX")) }

/// ~/Library/Caches/eufyX (pictures; safe to delete).
#[cfg(target_os = "macos")]
pub fn cache_dir() -> PathBuf { made(env_dir("HOME").join("Library/Caches/eufyX")) }

/// ~/Library/Application Support/eufyX (logs, when enabled, and notifications' pictures).
#[cfg(target_os = "macos")]
pub fn local_dir() -> PathBuf { data_dir() }

/// Write via a temporary file and a rename, so a crash never leaves half a file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    if std::fs::rename(&tmp, path).is_err() {
        std::fs::write(path, bytes)?;
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}

#[cfg(windows)]
fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: plain.len() as u32, pbData: plain.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(&input, windows::core::w!("eufyX"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Some(v)
    }
}

#[cfg(windows)]
fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: sealed.len() as u32, pbData: sealed.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        // Wipe the plain copy Windows handed us before giving it back.
        std::ptr::write_bytes(out.pbData, 0, out.cbData as usize);
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Some(v)
    }
}

/// AES-256-GCM under the Keychain's key: a random nonce, then the sealed text.
#[cfg(target_os = "macos")]
fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    use aes_gcm::aead::{Aead, KeyInit};
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(&crate::mac::keychain::key()?).ok()?;
    let nonce: [u8; 12] = rand::random();
    let mut out = nonce.to_vec();
    out.extend(cipher.encrypt(&nonce.into(), plain).ok()?);
    Some(out)
}

#[cfg(target_os = "macos")]
fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
    use aes_gcm::aead::{Aead, KeyInit};
    if sealed.len() < 12 {
        return None;
    }
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(&crate::mac::keychain::key()?).ok()?;
    let (nonce, body) = sealed.split_at(12);
    cipher.decrypt(nonce.into(), body).ok()
}

/// A [`SessionStore`] in one encrypted file (only this user can read it: DPAPI on Windows, the Keychain's key on
/// macOS). Holds the text in memory after the first read, so the core's frequent loads don't decrypt each time.
pub struct SealedStore {
    path: PathBuf,
    cached: Mutex<Option<Option<String>>>,
}

impl SealedStore {
    pub fn new(path: PathBuf) -> SealedStore { SealedStore { path, cached: Mutex::new(None) } }
    pub fn exists(&self) -> bool { self.load().is_some() }
}

impl SessionStore for SealedStore {
    fn load(&self) -> Option<String> {
        let mut c = self.cached.lock().unwrap();
        if let Some(v) = c.as_ref() {
            return v.clone();
        }
        let v = std::fs::read(&self.path).ok().and_then(|b| unprotect(&b)).and_then(|p| String::from_utf8(p).ok());
        *c = Some(v.clone());
        v
    }

    fn save(&self, json: &str) {
        *self.cached.lock().unwrap() = Some(Some(json.to_string()));
        if let Some(sealed) = protect(json.as_bytes()) {
            let _ = write_atomic(&self.path, &sealed);
        }
    }

    fn clear(&self) {
        *self.cached.lock().unwrap() = Some(None);
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn session_store() -> SealedStore { SealedStore::new(data_dir().join("session.bin")) }
pub fn remote_key_store() -> SealedStore { SealedStore::new(data_dir().join("remote-keys.bin")) }

/// The test hook (see the module docs): copy a plain session file into the encrypted store when none is stored.
/// The source is only read.
pub fn import_session_if_asked(store: &SealedStore) {
    let Some(path) = std::env::var_os("EUFYX_IMPORT_SESSION") else { return };
    if store.exists() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    if eufy_core::EufySession::from_json(&text).map(|s| s.is_usable()).unwrap_or(false) {
        store.save(&text);
    }
}
