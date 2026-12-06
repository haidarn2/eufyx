//! Keys kept between runs in the `remote_keys` [`SessionStore`] (DPAPI-encrypted by the app): each HomeBase's DSK key
//! (so a cold start away from home doesn't wait on the cloud) and the cloud cipher (ECC) keys the level-2 handshake
//! needs (research §8: saves the ~335 ms `get_ciphers` call on the first connect after launch).
//!
//! JSON: `{"<stationSn>": {"key", "at", "expires"}, …, "_ciphers": {"<cipherId>": {"ecc", "rsa", "at"}}}` (the DSK part
//! is the Android app's format).

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::api::SessionStore;
use crate::bytes::now_ms;
use crate::json as j;
use crate::p2p::CipherKeys;

#[derive(Clone, Debug)]
pub(crate) struct Dsk { pub key: String, pub at: i64, pub expires: Option<i64> }

impl Dsk {
    pub fn usable(&self) -> bool { self.expires.map(|e| now_ms() < e - 600_000).unwrap_or(true) }
    pub fn stale(&self) -> bool { now_ms() - self.at > 12 * 3600_000 }
}

#[derive(Clone)]
struct Cipher { keys: CipherKeys, at: i64 }

pub(crate) struct KeyStore {
    store: Option<Arc<dyn SessionStore>>,
    dsk: Mutex<HashMap<String, Dsk>>,
    ciphers: Mutex<HashMap<i32, Cipher>>,
}

impl KeyStore {
    pub fn new(store: Option<Arc<dyn SessionStore>>) -> KeyStore {
        let mut dsk = HashMap::new();
        let mut ciphers = HashMap::new();
        if let Some(Value::Object(o)) = store.as_ref().and_then(|s| s.load()).and_then(|t| j::parse(&t)) {
            for (k, v) in o {
                if k == "_ciphers" {
                    if let Value::Object(c) = v {
                        for (id, e) in c {
                            let Ok(id) = id.parse::<i32>() else { continue };
                            let keys = CipherKeys { ecc: j::s(e.get("ecc")), rsa: j::s(e.get("rsa")) };
                            if keys.ecc.is_some() || keys.rsa.is_some() { ciphers.insert(id, Cipher { keys, at: j::l(e.get("at")).unwrap_or(0) }); }
                        }
                    }
                    continue;
                }
                let Some(key) = j::s(v.get("key")) else { continue };
                dsk.insert(k, Dsk { key, at: j::l(v.get("at")).unwrap_or(0), expires: j::l(v.get("expires")) });
            }
        }
        KeyStore { store, dsk: Mutex::new(dsk), ciphers: Mutex::new(ciphers) }
    }

    fn save(&self) {
        let Some(store) = &self.store else { return };
        let mut o = Map::new();
        for (sn, d) in self.dsk.lock().unwrap().iter() {
            let mut e = Map::new();
            e.insert("key".into(), d.key.clone().into());
            e.insert("at".into(), d.at.into());
            if let Some(x) = d.expires { e.insert("expires".into(), x.into()); }
            o.insert(sn.clone(), Value::Object(e));
        }
        let mut c = Map::new();
        for (id, k) in self.ciphers.lock().unwrap().iter() {
            c.insert(id.to_string(), j::json!({"ecc": k.keys.ecc, "rsa": k.keys.rsa, "at": k.at}));
        }
        if !c.is_empty() { o.insert("_ciphers".into(), Value::Object(c)); }
        store.save(&Value::Object(o).to_string());
    }

    pub fn dsk(&self, sn: &str) -> Option<Dsk> { self.dsk.lock().unwrap().get(sn).cloned() }

    pub fn put_dsk(&self, sn: &str, d: Dsk) {
        self.dsk.lock().unwrap().insert(sn.to_string(), d);
        self.save();
    }

    pub fn cipher(&self, id: i32) -> Option<CipherKeys> { self.ciphers.lock().unwrap().get(&id).map(|c| c.keys.clone()) }

    pub fn put_cipher(&self, id: i32, keys: CipherKeys) {
        self.ciphers.lock().unwrap().insert(id, Cipher { keys, at: now_ms() });
        self.save();
    }

    /// A key that failed to derive the session key (rotated by eufy): forget it.
    pub fn drop_cipher(&self, id: i32) {
        if self.ciphers.lock().unwrap().remove(&id).is_some() { self.save(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::MemorySessionStore;

    #[test]
    fn roundtrip() {
        let mem: Arc<dyn SessionStore> = Arc::new(MemorySessionStore::default());
        let k = KeyStore::new(Some(mem.clone()));
        k.put_dsk("S1", Dsk { key: "k".into(), at: 5, expires: None });
        k.put_cipher(3, CipherKeys { ecc: Some("ab".into()), rsa: None });
        let k2 = KeyStore::new(Some(mem));
        assert_eq!(k2.dsk("S1").unwrap().key, "k");
        assert_eq!(k2.cipher(3).unwrap().ecc.as_deref(), Some("ab"));
    }
}
