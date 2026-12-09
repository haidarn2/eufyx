//! P2P sessions per station (Kotlin `Stations.kt`): one long-lived control session (commands, database, 24/7,
//! downloads) and short-lived media sessions (one per live stream), a warm spare, plus the cloud cipher keys the
//! level-2 negotiation needs (cached in memory and in the key store). Our sessions to a station take turns at the LAN
//! lookup (`lan_turn.rs`), and the spare waits for the live views still connecting.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use crate::api::Error;
use crate::bytes::tail4;
use crate::cloud::EufyCloud;
use crate::json as j;
use crate::keys::KeyStore;
use crate::lan_turn::{LanTurnstile, TurnKind};
use crate::p2p::{CipherKeys, CipherResolver, CloudLookup, NewSession, P2PSession};
use crate::station_table::StationTables;
use crate::Log;

pub(crate) const SPARE_TTL: Duration = Duration::from_secs(180);
const FAILURE_REUSE: Duration = Duration::from_secs(2);
const RETIRE_GRACE: Duration = Duration::from_secs(20);

/// `cloud`: how to reach the station from outside the LAN (None = LAN only).
#[derive(Clone)]
pub(crate) struct StationAddr { pub sn: String, pub p2p_did: String, pub lan_ip: Option<Ipv4Addr>, pub admin_user_id: String, pub cloud: Option<CloudLookup> }

struct Spare { session: Arc<P2PSession>, at: Instant }

#[derive(Default)]
struct Maps {
    control: HashMap<String, Arc<P2PSession>>,
    last_failure: HashMap<String, (Instant, Error)>,
    paths: HashMap<String, &'static str>,
    open: Vec<(Arc<P2PSession>, u64)>, // with the generation each began in
    pending_spares: Vec<Arc<P2PSession>>,
    connecting: Vec<Arc<P2PSession>>,
    spares: HashMap<String, Spare>,
    spare_starting: HashSet<String>,
    /// Each station's LAN lookup turnstile, shared by every session to it.
    turnstiles: HashMap<String, Arc<LanTurnstile>>,
}

pub(crate) struct Stations {
    me: Weak<Stations>,
    cloud: Arc<EufyCloud>,
    keys: Arc<KeyStore>,
    log: Log,
    rt: tokio::runtime::Handle,
    m: Mutex<Maps>,
    open_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    cipher_lock: tokio::sync::Mutex<()>,
    /// Bumped by [`Stations::retire`]: sessions begun before it are on the old network.
    generation: AtomicU64,
    pub keep_spare: AtomicBool,
    /// Media sessions still connecting, per station (not spares): a spare waits for them.
    media_connecting: tokio::sync::watch::Sender<HashMap<String, usize>>,
    /// The param table each station pushes on every session (1103 on channel 255), kept per station.
    pub tables: Arc<StationTables>,
}

/// Counts a media session as connecting until dropped (also when its caller goes away mid-connect).
struct MediaConnecting<'a> { st: &'a Stations, sn: String }
impl<'a> MediaConnecting<'a> {
    fn new(st: &'a Stations, sn: &str) -> Self {
        st.media_connecting.send_modify(|m| *m.entry(sn.to_string()).or_default() += 1);
        MediaConnecting { st, sn: sn.to_string() }
    }
}
impl Drop for MediaConnecting<'_> {
    fn drop(&mut self) {
        self.st.media_connecting.send_modify(|m| if let Some(n) = m.get_mut(&self.sn) { *n -= 1; if *n == 0 { m.remove(&self.sn); } });
    }
}

/// Closes a session that's still connecting when its caller goes away (a dropped future).
struct CloseOnDrop(Option<Arc<P2PSession>>, &'static str);
impl CloseOnDrop { fn disarm(mut self) -> Arc<P2PSession> { self.0.take().unwrap() } }
impl Drop for CloseOnDrop { fn drop(&mut self) { if let Some(s) = self.0.take() { s.close(self.1); } } }

impl Stations {
    pub fn new(cloud: Arc<EufyCloud>, keys: Arc<KeyStore>, log: Log, rt: tokio::runtime::Handle) -> Arc<Stations> {
        Arc::new_cyclic(|me| Stations {
            me: me.clone(), cloud, keys, log, rt, m: Mutex::new(Maps::default()), open_locks: Mutex::new(HashMap::new()),
            cipher_lock: tokio::sync::Mutex::new(()), generation: AtomicU64::new(0), keep_spare: AtomicBool::new(true),
            media_connecting: tokio::sync::watch::channel(HashMap::new()).0,
            tables: Arc::new(StationTables::default()),
        })
    }

    pub fn path(&self, station_sn: &str) -> Option<&'static str> { self.m.lock().unwrap().paths.get(station_sn).copied() }

    /// Every open, connected session to the station (control, spare, media), for the stats panel.
    pub fn sessions_of(&self, station_sn: &str) -> Vec<Arc<P2PSession>> {
        self.m.lock().unwrap().open.iter().filter(|(s, _)| s.station_sn == station_sn && s.is_connected()).map(|(s, _)| s.clone()).collect()
    }

    /// The cloud cipher keys for a cipher id: memory / key store, else `get_ciphers` (one call per id). `fresh`:
    /// the held key failed to derive the session key, so refetch it.
    async fn cipher_keys(&self, cipher_id: i32, admin: &str, station_sn: &str, fresh: bool) -> Option<CipherKeys> {
        if fresh { self.keys.drop_cipher(cipher_id); }
        if let Some(k) = self.keys.cipher(cipher_id) { return Some(k); }
        let _g = self.cipher_lock.lock().await;
        if let Some(k) = self.keys.cipher(cipher_id) { return Some(k); }
        let list = match self.cloud.ciphers(&[cipher_id], admin, station_sn).await {
            Ok(l) => l,
            Err(e) => { (self.log)(&format!("[stations] get_ciphers failed: {}", e.msg)); return None; }
        };
        let mut c = list.iter().find(|x| j::i(x.get("cipher_id")) == Some(cipher_id));
        if c.and_then(|x| x.get("ecc_private_key")).is_none() && list.first().and_then(|x| x.get("ecc_private_key")).is_some() { c = list.first(); }
        let keys = c.map(|x| CipherKeys { ecc: j::s(x.get("ecc_private_key")), rsa: j::s(x.get("private_key")) })?;
        if keys.ecc.is_some() || keys.rsa.is_some() { self.keys.put_cipher(cipher_id, keys.clone()); }
        Some(keys)
    }

    /// `kind`: its place in the station's LAN lookup line (live views first, then control, then the spare).
    pub fn new_session(&self, addr: &StationAddr, label: &str, kind: TurnKind) -> Result<Arc<P2PSession>, Error> {
        let me = self.me.clone();
        let (admin, sn) = (addr.admin_user_id.clone(), addr.sn.clone());
        let resolver: CipherResolver = Arc::new(move |id, fresh| {
            let me = me.clone();
            let (admin, sn) = (admin.clone(), sn.clone());
            Box::pin(async move { me.upgrade()?.cipher_keys(id, &admin, &sn, fresh).await })
        });
        let s = P2PSession::start(NewSession {
            station_sn: addr.sn.clone(),
            p2p_did: addr.p2p_did.clone(),
            local_address: addr.lan_ip,
            admin_user_id: addr.admin_user_id.clone(),
            resolver: Some(resolver),
            log: self.log.clone(),
            label: label.to_string(),
            cloud: addr.cloud.clone(),
            lan_turn: Some(self.m.lock().unwrap().turnstiles.entry(addr.sn.clone()).or_default().join(kind)),
        }, self.rt.clone()).map_err(|e| Error::Other(format!("could not open a UDP socket: {e}")))?;
        let gen = self.generation.load(Ordering::Relaxed);
        self.m.lock().unwrap().open.push((s.clone(), gen));
        std::mem::forget(s.add_frame_listener(self.tables.listener(&addr.sn)));
        let me = self.me.clone();
        let weak = Arc::downgrade(&s);
        std::mem::forget(s.add_close_listener(Arc::new(move || {
            if let (Some(st), Some(s)) = (me.upgrade(), weak.upgrade()) { st.m.lock().unwrap().open.retain(|(x, _)| !Arc::ptr_eq(x, &s)); }
        })));
        Ok(s)
    }

    fn note_connected(&self, sn: &str, s: &Arc<P2PSession>, gen: u64) {
        if gen != self.generation.load(Ordering::Relaxed) { return; } // began on a network since left
        if let Some(p) = s.path() { self.m.lock().unwrap().paths.insert(sn.to_string(), p); }
        let me = self.me.clone();
        let sn = sn.to_string();
        std::mem::forget(s.add_close_listener(Arc::new(move || {
            let Some(st) = me.upgrade() else { return };
            let mut m = st.m.lock().unwrap();
            let ctl = m.control.get(&sn).map(|c| c.is_connected()).unwrap_or(false);
            let spare = m.spares.get(&sn).map(|c| c.session.is_connected()).unwrap_or(false);
            if !ctl && !spare { m.paths.remove(&sn); }
        })));
    }

    /// The newest session to the station begun since the last network switch, spares aside: how far it got.
    pub fn connect_stage(&self, station_sn: &str) -> Option<(&'static str, Option<&'static str>)> {
        let g = self.generation.load(Ordering::Relaxed);
        let m = self.m.lock().unwrap();
        let is_spare = |s: &Arc<P2PSession>| m.pending_spares.iter().any(|x| Arc::ptr_eq(x, s)) || m.spares.values().any(|x| Arc::ptr_eq(&x.session, s));
        m.open.iter().filter(|(s, sg)| s.station_sn == station_sn && *sg == g && !is_spare(s) && !s.is_closed())
            .max_by_key(|(s, _)| s.created_at_ms()).map(|(s, _)| (s.stage(), s.path()))
    }

    fn lock_for(&self, sn: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.open_locks.lock().unwrap().entry(sn.to_string()).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))).clone()
    }

    /// The station's control session, connected and (when the station offers one) holding its level-2 key.
    /// The station's control session if it is open and answering, else None.
    pub fn open_control_session(&self, station_sn: &str) -> Option<Arc<P2PSession>> {
        self.m.lock().unwrap().control.get(station_sn).filter(|s| s.is_connected() && s.path_answering()).cloned()
    }

    pub async fn control_session(&self, addr: &StationAddr) -> Result<Arc<P2PSession>, Error> {
        match self.open_control(addr).await {
            Err(ControlErr::Stale) => match self.open_control(addr).await { Ok(s) => Ok(s), Err(ControlErr::Stale) => Err(Error::Other("the network changed while connecting".into())), Err(ControlErr::E(e)) => Err(e) },
            Err(ControlErr::E(e)) => Err(e),
            Ok(s) => Ok(s),
        }
    }

    async fn open_control(&self, addr: &StationAddr) -> Result<Arc<P2PSession>, ControlErr> {
        if let Some(s) = self.m.lock().unwrap().control.get(&addr.sn) { if s.is_connected() && s.path_answering() { return Ok(s.clone()); } }
        let lock = self.lock_for(&addr.sn);
        let _g = lock.lock().await;
        let stale = {
            let mut m = self.m.lock().unwrap();
            // Many callers ask together; when the station can't be reached, fail them all with the same error.
            if let Some((at, e)) = m.last_failure.get(&addr.sn) { if at.elapsed() < FAILURE_REUSE { return Err(ControlErr::E(e.clone())); } }
            match m.control.get(&addr.sn).cloned() {
                Some(s) if s.is_connected() && s.path_answering() => return Ok(s),
                Some(s) => { m.control.remove(&addr.sn); Some(s) }
                None => None,
            }
        };
        // Closed outside the lock: the session's close listeners (above, and note_connected's) take it themselves.
        if let Some(s) = stale { s.close(if s.is_connected() { "replaced: the station stopped answering the heartbeat" } else { "replaced: not connected" }); }
        let t0 = Instant::now();
        let gen = self.generation.load(Ordering::Relaxed);
        let s = self.new_session(addr, &format!("{}/ctl", tail4(&addr.sn)), TurnKind::Control).map_err(ControlErr::E)?;
        self.m.lock().unwrap().connecting.push(s.clone());
        let guard = CloseOnDrop(Some(s.clone()), "cancelled while connecting (caller went away)");
        let r = async {
            s.await_connected(None).await?;
            s.await_level2(Duration::from_secs(10)).await;
            Ok::<(), Error>(())
        }.await;
        self.m.lock().unwrap().connecting.retain(|x| !Arc::ptr_eq(x, &s));
        let s = guard.disarm();
        if let Err(e) = r {
            s.close(&format!("control connect failed: {e}"));
            if gen != self.generation.load(Ordering::Relaxed) { return Err(ControlErr::Stale); }
            self.m.lock().unwrap().last_failure.insert(addr.sn.clone(), (Instant::now(), e.clone()));
            return Err(ControlErr::E(e));
        }
        if gen != self.generation.load(Ordering::Relaxed) {
            // The network changed while this connected: serve this caller, but don't keep it.
            let s2 = s.clone();
            self.rt.spawn(async move { tokio::time::sleep(RETIRE_GRACE).await; s2.close("the network changed"); });
            return Ok(s);
        }
        self.m.lock().unwrap().last_failure.remove(&addr.sn);
        self.note_connected(&addr.sn, &s, gen);
        (self.log)(&format!("[stations] control session to {} ready in {} ms (level-2: {})", tail4(&addr.sn), t0.elapsed().as_millis(), s.has_level2_key()));
        let me = self.me.clone();
        let (sn, weak) = (addr.sn.clone(), Arc::downgrade(&s));
        std::mem::forget(s.add_close_listener(Arc::new(move || {
            if let (Some(st), Some(s)) = (me.upgrade(), weak.upgrade()) {
                let mut m = st.m.lock().unwrap();
                if m.control.get(&sn).map(|c| Arc::ptr_eq(c, &s)).unwrap_or(false) { m.control.remove(&sn); }
            }
        })));
        self.m.lock().unwrap().control.insert(addr.sn.clone(), s.clone());
        Ok(s)
    }

    async fn open_media(&self, addr: &StationAddr, label: &str, spare: bool) -> Result<Arc<P2PSession>, Error> {
        let gen = self.generation.load(Ordering::Relaxed);
        let _connecting = (!spare).then(|| MediaConnecting::new(self, &addr.sn));
        let s = self.new_session(addr, label, if spare { TurnKind::Spare } else { TurnKind::Media })?;
        if spare { self.m.lock().unwrap().pending_spares.push(s.clone()); }
        let guard = CloseOnDrop(Some(s.clone()), "cancelled while connecting (caller went away)");
        let r = async {
            s.await_connected(None).await?;
            if !s.await_level2(Duration::from_secs(10)).await { return Err(Error::Other(format!("no level-2 key from {}", tail4(&addr.sn)))); }
            Ok(())
        }.await;
        if spare { self.m.lock().unwrap().pending_spares.retain(|x| !Arc::ptr_eq(x, &s)); }
        let s = guard.disarm();
        if let Err(e) = r { s.close(&format!("media connect failed: {e}")); return Err(e); }
        self.note_connected(&addr.sn, &s, gen);
        if spare && gen != self.generation.load(Ordering::Relaxed) {
            s.close("the network changed while it connected");
            return Err(Error::Other("stale spare".into()));
        }
        Ok(s)
    }

    /// A dedicated session for one media stream (a warm spare when one is ready). The caller closes it.
    pub async fn media_session(&self, addr: &StationAddr, label: &str) -> Result<Arc<P2PSession>, Error> {
        let spare = self.m.lock().unwrap().spares.remove(&addr.sn);
        let s = match spare {
            Some(sp) if sp.session.is_connected() && sp.session.has_level2_key() && sp.session.path_answering() && sp.at.elapsed() < SPARE_TTL => sp.session,
            other => {
                if let Some(sp) = other { sp.session.close("spare session expired or unusable"); }
                self.open_media(addr, label, false).await?
            }
        };
        if self.keep_spare.load(Ordering::Relaxed) { self.prepare_spare(addr); }
        Ok(s)
    }

    /// Wait until no live view to the station is still connecting: a spare looking up meanwhile would hold the LAN
    /// lookup turn, and the station's quiet time after answering it, while a live view waits.
    async fn media_settled(&self, sn: &str) {
        let mut rx = self.media_connecting.subscribe();
        let _ = rx.wait_for(|m| !m.contains_key(sn)).await;
    }

    /// Open a spare media session for the station in the background (no-op when one is ready), once the live views
    /// to it have connected.
    pub fn prepare_spare(&self, addr: &StationAddr) {
        {
            let mut m = self.m.lock().unwrap();
            if m.spares.contains_key(&addr.sn) || !m.spare_starting.insert(addr.sn.clone()) { return; }
        }
        let Some(me) = self.me.upgrade() else { return };
        let addr = addr.clone();
        self.rt.spawn(async move {
            me.media_settled(&addr.sn).await;
            let r = me.open_media(&addr, &format!("{}/spare", tail4(&addr.sn)), true).await;
            me.m.lock().unwrap().spare_starting.remove(&addr.sn);
            match r {
                Ok(s) => {
                    let exists = {
                        let mut m = me.m.lock().unwrap();
                        if m.spares.contains_key(&addr.sn) { true } else { m.spares.insert(addr.sn.clone(), Spare { session: s.clone(), at: Instant::now() }); false }
                    };
                    if exists { s.close("a spare already exists"); return; }
                    tokio::time::sleep(SPARE_TTL).await;
                    let unused = {
                        let mut m = me.m.lock().unwrap();
                        let same = m.spares.get(&addr.sn).map(|x| Arc::ptr_eq(&x.session, &s)).unwrap_or(false);
                        if same { m.spares.remove(&addr.sn); }
                        same
                    };
                    if unused { s.close("unused spare expired"); }
                }
                Err(e) => if !e.to_string().contains("stale spare") { (me.log)(&format!("[stations] spare session failed: {e}")) },
            }
        });
    }

    /// The network changed (or a stream stalled): new requests get new sessions, while the current ones are left to
    /// finish what they're doing and closed after a grace period. The known path stays until a new session replaces it.
    pub fn retire(&self, reason: &str) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        let (connecting, old, spares, pending) = {
            let mut m = self.m.lock().unwrap();
            m.last_failure.clear();
            (std::mem::take(&mut m.connecting), m.control.drain().map(|(_, s)| s).collect::<Vec<_>>(),
             m.spares.drain().map(|(_, s)| s.session).collect::<Vec<_>>(), std::mem::take(&mut m.pending_spares))
        };
        for s in connecting.iter().chain(&spares).chain(&pending) { s.close(reason); }
        if !old.is_empty() {
            let reason = reason.to_string();
            self.rt.spawn(async move { tokio::time::sleep(RETIRE_GRACE).await; for s in old { s.close(&reason); } });
        }
    }

    /// Close every session but stay usable (the next call reconnects).
    pub fn close_sessions(&self, reason: &str) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        let all: Vec<Arc<P2PSession>> = {
            let mut m = self.m.lock().unwrap();
            m.last_failure.clear();
            m.paths.clear();
            let mut v = std::mem::take(&mut m.connecting);
            v.extend(std::mem::take(&mut m.pending_spares));
            v.extend(m.control.drain().map(|(_, s)| s));
            v.extend(m.spares.drain().map(|(_, s)| s.session));
            v
        };
        for s in all { s.close(reason); }
    }

    pub fn close_all(&self) {
        let all: Vec<Arc<P2PSession>> = {
            let mut m = self.m.lock().unwrap();
            let mut v: Vec<_> = m.control.drain().map(|(_, s)| s).collect();
            v.extend(m.spares.drain().map(|(_, s)| s.session));
            v.extend(m.open.iter().map(|(s, _)| s.clone()));
            v.extend(std::mem::take(&mut m.connecting));
            v.extend(std::mem::take(&mut m.pending_spares));
            v
        };
        for s in all { s.close("backend closed"); }
    }
}

enum ControlErr { Stale, E(Error) }
