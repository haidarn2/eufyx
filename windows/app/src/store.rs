//! Where the app keeps things, and the signed-in session (DPAPI-encrypted, bound to this Windows user).
//!
//! - %APPDATA%\eufyX: session.bin, remote-keys.bin (encrypted), settings.json
//! - %LOCALAPPDATA%\eufyX\cache: the home screen as last seen (devices, card pictures) and event pictures
//!
//! Test hook: with `EUFYX_IMPORT_SESSION=<path>` and no stored session, that plain session file (the Node server's
//! `.eufy-session.json` format) is taken in once: read only, never modified.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use eufy_core::SessionStore;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir())
}

/// %APPDATA%\eufyX (roaming: settings and the session).
pub fn data_dir() -> PathBuf {
    let d = env_dir("APPDATA").join("eufyX");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// %LOCALAPPDATA%\eufyX\cache (pictures; safe to delete).
pub fn cache_dir() -> PathBuf {
    let d = env_dir("LOCALAPPDATA").join("eufyX").join("cache");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// %LOCALAPPDATA%\eufyX (logs, when enabled).
pub fn local_dir() -> PathBuf {
    let d = env_dir("LOCALAPPDATA").join("eufyX");
    let _ = std::fs::create_dir_all(&d);
    d
}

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

/// A [`SessionStore`] in one DPAPI-encrypted file (only this Windows user can read it). Holds the text in memory
/// after the first read, so the core's frequent loads don't decrypt each time.
pub struct DpapiStore {
    path: PathBuf,
    cached: Mutex<Option<Option<String>>>,
}

impl DpapiStore {
    pub fn new(path: PathBuf) -> DpapiStore { DpapiStore { path, cached: Mutex::new(None) } }
    pub fn exists(&self) -> bool { self.load().is_some() }
}

impl SessionStore for DpapiStore {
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

pub fn session_store() -> DpapiStore { DpapiStore::new(data_dir().join("session.bin")) }
pub fn remote_key_store() -> DpapiStore { DpapiStore::new(data_dir().join("remote-keys.bin")) }

/// The test hook (see the module docs): copy a plain session file into the encrypted store when none is stored.
/// The source is only read.
pub fn import_session_if_asked(store: &DpapiStore) {
    let Some(path) = std::env::var_os("EUFYX_IMPORT_SESSION") else { return };
    if store.exists() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    if eufy_core::EufySession::from_json(&text).map(|s| s.is_usable()).unwrap_or(false) {
        store.save(&text);
    }
}
