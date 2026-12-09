//! A P2P (UDP) session to one station (Kotlin `P2PSession.kt`, SDK `P2PSession`): lookup, handshake, per-datagram
//! ACKs, in-order delivery with a short reorder window, frame reassembly, level-1 (AES-128-ECB) and level-2
//! (AES-256-GCM, key from CMD_GATEWAYINFO via the cloud cipher) crypto, retransmission of our commands until
//! acknowledged, heartbeat and a clean END.
//!
//! Finding the station: on the LAN by the lookup (to its LAN address, the subnet broadcast and 255.255.255.255); the
//! lookup answer comes from the station's per-session port, and we answer it with `F1 42` (P2P_RDY) carrying the
//! CHECK_CAM payload, which skips the HomeBase's ~270 ms NAT-punch routine (research §1). Sending to that port first
//! also opens the stateful firewall mapping for its replies. If the station doesn't acknowledge anything within
//! ~500 ms, the standard CHECK_CAM path runs instead. With a [`CloudLookup`], from anywhere: eufy's lookup servers
//! (LOOKUP_WITH_KEY) answer with the station's public address and both sides punch through their NATs with CHECK_CAM;
//! if that hasn't connected 2.5 s after the servers accepted the request, a eufy relay is tried as well.
//!
//! Our sessions to one station take turns at the LAN lookup ([`LanTurn`]): the HomeBase gives lookups that arrive
//! together the same session port, which only one session can have.
//!
//! Threading: one "pump" thread per session receives datagrams, runs timers between reads and calls the frame
//! listeners in order. Listeners must be quick. Sending is safe from any thread (straight to the socket).

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use crate::api::Error;
use crate::bytes::{c_string, i32le, now_ms, u16be, u32be};
use crate::crypto::{self, GcmKey, GCM_AAD};
use crate::json as j;
use crate::lan_turn::LanTurn;
use crate::wire::{self, cmd};
use crate::Log;

/// One reassembled P2P frame. `data` is decrypted (level 1/2) for commands; media frames are left as received.
pub(crate) struct P2PFrame {
    pub command_id: u16,
    pub channel: u8,
    pub sign_code: u8,
    #[allow(dead_code)]
    pub version: u8,
    pub data_type: u8,
    /// Decrypted body (the raw body for media and clear frames).
    pub data: Vec<u8>,
    /// The body as received, when it differs from `data`.
    raw_body: Option<Vec<u8>>,
    /// Parsed JSON when the body is a JSON text (non-media frames only).
    pub json: Option<Value>,
}

impl P2PFrame {
    pub fn raw(&self) -> &[u8] { self.raw_body.as_deref().unwrap_or(&self.data) }
    pub fn j(&self, k: &str) -> Option<&Value> { self.json.as_ref().and_then(|v| v.get(k)) }
}

#[derive(Clone, Debug)]
pub(crate) struct CipherKeys { pub ecc: Option<String>, #[allow(dead_code)] pub rsa: Option<String> }

/// How to reach a station from anywhere: its DSK key and eufy's lookup servers for it (from `app_conn`).
#[derive(Clone)]
pub(crate) struct CloudLookup { pub dsk_key: String, pub servers: Vec<SocketAddrV4> }

/// (cipher id, fresh) → keys; `fresh` refetches from the cloud (a persisted key failed to derive the session key).
pub(crate) type CipherResolver = Arc<dyn Fn(i32, bool) -> Pin<Box<dyn Future<Output = Option<CipherKeys>> + Send>> + Send + Sync>;
pub(crate) type FrameListener = Arc<dyn Fn(&P2PFrame) + Send + Sync>;
type Hook = Arc<dyn Fn() + Send + Sync>;

/// The LAN gets this head start before the cloud lookup (a LAN answer takes ~2 ms here, ~0.3 s on Android).
const CLOUD_DELAY: Duration = Duration::from_millis(1200);
/// Also try a relay once the direct punch hasn't connected this long after the lookup servers accepted.
const RELAY_AFTER: Duration = Duration::from_millis(2500);
/// A relay handshake step that gets no answer this long is stuck: start over with another relay.
const RELAY_STEP_TIMEOUT: Duration = Duration::from_secs(4);
/// The LAN shortcut's fallback: no acknowledgement from the station this long after P2P_RDY → CHECK_CAM.
const FAST_FALLBACK: Duration = Duration::from_millis(500);
const LEVEL2_SEQ_BASE: u32 = 16909056;
pub(crate) const STATION_TABLE_QUERY: [u8; 8] = [0xff, 0, 0, 0, 0x87, 0x03, 0, 0];

/// (Read once: both are asked for every datagram received.)
fn debug_p2p() -> bool { static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *V.get_or_init(|| std::env::var_os("EUFY_DEBUG_P2P").is_some()) }
fn fast_enabled() -> bool { std::env::var_os("EUFY_NO_FAST_LAN").is_none() }
/// Diagnostics: EUFY_NO_LAN=1 skips the LAN lookup (cloud lookup first; the station may still answer on the LAN);
/// EUFY_FORCE_RELAY=1 also ignores LAN answers and doesn't punch, so only a eufy relay can connect.
fn no_lan() -> bool { std::env::var_os("EUFY_NO_LAN").is_some() || force_relay() }
fn force_relay() -> bool { static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *V.get_or_init(|| std::env::var_os("EUFY_FORCE_RELAY").is_some()) }

fn is_lan(ip: &Ipv4Addr) -> bool { ip.is_private() || ip.is_link_local() }

struct Listeners<T: ?Sized> { list: RwLock<Arc<Vec<(u64, Arc<T>)>>> }

impl<T: ?Sized> Listeners<T> {
    fn new() -> Self { Listeners { list: RwLock::new(Arc::new(Vec::new())) } }
    fn add(&self, id: u64, l: Arc<T>) {
        let mut g = self.list.write().unwrap();
        let mut v: Vec<_> = g.as_ref().clone();
        v.push((id, l));
        *g = Arc::new(v);
    }
    fn remove(&self, id: u64) {
        let mut g = self.list.write().unwrap();
        if g.iter().any(|(i, _)| *i == id) {
            let v: Vec<_> = g.iter().filter(|(i, _)| *i != id).cloned().collect();
            *g = Arc::new(v);
        }
    }
    fn snapshot(&self) -> Arc<Vec<(u64, Arc<T>)>> { self.list.read().unwrap().clone() }
    fn clear(&self) { *self.list.write().unwrap() = Arc::new(Vec::new()); }
}

struct Unacked { datagram: Vec<u8>, first: Instant, last: Instant }

struct SendState { seq: u16, level2_seq: u32, unacked: HashMap<u16, Unacked>, clear_count: u8 }

struct Level2 { key: [u8; 32], gcm: Arc<GcmKey> }

type DbWaiter = Box<dyn FnMut(&[u8]) + Send>;

pub(crate) struct P2PSession {
    pub station_sn: String,
    p2p_did: String,
    local_address: Option<Ipv4Addr>,
    pub admin_user_id: String,
    resolver: Option<CipherResolver>,
    pub(crate) log: Log,
    pub label: String,
    cloud: Option<CloudLookup>,
    /// This session's place in the station's LAN lookup line (None: it looks whenever it likes).
    lan_turn: Option<LanTurn>,
    level1_key: Vec<u8>,
    did_buf: [u8; 20],
    socket: UdpSocket,
    rt: tokio::runtime::Handle,
    created: Instant,
    created_at_ms: i64,

    closed: AtomicBool,
    close_reason: Mutex<Option<String>>,
    connected_tx: tokio::sync::watch::Sender<bool>,
    level2_tx: tokio::sync::watch::Sender<Option<bool>>,
    peer: RwLock<Option<SocketAddr>>,
    level2: RwLock<Option<Level2>>,
    gateway_cipher_id: AtomicI32,
    level2_negotiating: AtomicBool,
    /// Milliseconds since `created` of the last PONG/ACK from the peer (0 = never).
    last_peer_answer: AtomicU64,
    connected_at_ms: AtomicI64,
    path: Mutex<Option<&'static str>>,
    relay_step: Mutex<Option<&'static str>>,
    saw_lookup_addr: AtomicBool,
    accepted: AtomicBool,
    send: Mutex<SendState>,
    next_id: AtomicU64,
    frame_listeners: Listeners<dyn Fn(&P2PFrame) + Send + Sync>,
    gap_listeners: Listeners<dyn Fn() + Send + Sync>,
    close_listeners: Listeners<dyn Fn() + Send + Sync>,
    db_waiter: Mutex<Option<DbWaiter>>,
    db_lock: tokio::sync::Mutex<()>,
    db_timed_out_at: AtomicI64,
    send_failures: Mutex<HashSet<String>>,
    /// The station answered CMD_GATEWAYINFO with a refusal (-103): no level-2 key, commands go in the clear (T8506 locks).
    gateway_refused: AtomicBool,
    /// A CMD_GATEWAYINFO of the RSA kind (version != 8): (cipher id, payload), opened on demand ([`P2PSession::derive_ecb_key`]).
    gateway_rsa: Mutex<Option<(i32, Vec<u8>)>>,
    /// The AES-128-ECB level-2 key an RSA gateway answer carries (keys 1350 set-payloads only).
    level2_ecb: RwLock<Option<[u8; 16]>>,

    pub rx_datagrams: AtomicU64,
    pub rx_bytes: AtomicU64,
    pub gaps_skipped: AtomicU64,
    rtt_ms: AtomicI32,
    ping_sent: Mutex<Option<Instant>>,
    last_pong: Mutex<Option<Vec<u8>>>,
}

/// Removes a frame listener when dropped.
pub(crate) struct ListenerGuard { session: Weak<P2PSession>, id: u64, kind: u8 }

impl Drop for ListenerGuard {
    fn drop(&mut self) {
        if let Some(s) = self.session.upgrade() {
            match self.kind { 0 => s.frame_listeners.remove(self.id), 1 => s.gap_listeners.remove(self.id), _ => s.close_listeners.remove(self.id) }
        }
    }
}

pub(crate) struct NewSession {
    pub station_sn: String,
    pub p2p_did: String,
    pub local_address: Option<Ipv4Addr>,
    pub admin_user_id: String,
    pub resolver: Option<CipherResolver>,
    pub log: Log,
    pub label: String,
    pub cloud: Option<CloudLookup>,
    pub lan_turn: Option<LanTurn>,
}

impl P2PSession {
    /// Make the socket and start the pump thread.
    pub fn start(n: NewSession, rt: tokio::runtime::Handle) -> std::io::Result<Arc<P2PSession>> {
        let sock = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
        let _ = sock.set_recv_buffer_size(4 * 1024 * 1024);
        sock.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)).into())?;
        let _ = sock.set_broadcast(true);
        let socket: UdpSocket = sock.into();
        socket.set_read_timeout(Some(Duration::from_millis(20)))?;
        let pump_socket = socket.try_clone()?;
        let s = Arc::new(P2PSession {
            level1_key: wire::level1_key(&n.station_sn, &n.p2p_did),
            did_buf: wire::p2p_did_to_buffer(&n.p2p_did),
            station_sn: n.station_sn,
            p2p_did: n.p2p_did,
            local_address: n.local_address,
            admin_user_id: n.admin_user_id,
            resolver: n.resolver,
            log: n.log,
            label: n.label,
            cloud: n.cloud,
            lan_turn: n.lan_turn,
            socket,
            rt,
            created: Instant::now(),
            created_at_ms: now_ms(),
            closed: AtomicBool::new(false),
            close_reason: Mutex::new(None),
            connected_tx: tokio::sync::watch::channel(false).0,
            level2_tx: tokio::sync::watch::channel(None).0,
            peer: RwLock::new(None),
            level2: RwLock::new(None),
            gateway_cipher_id: AtomicI32::new(-1),
            level2_negotiating: AtomicBool::new(false),
            last_peer_answer: AtomicU64::new(0),
            connected_at_ms: AtomicI64::new(0),
            path: Mutex::new(None),
            relay_step: Mutex::new(None),
            saw_lookup_addr: AtomicBool::new(false),
            accepted: AtomicBool::new(false),
            send: Mutex::new(SendState { seq: 0, level2_seq: 0, unacked: HashMap::new(), clear_count: 0 }),
            next_id: AtomicU64::new(1),
            frame_listeners: Listeners::new(),
            gap_listeners: Listeners::new(),
            close_listeners: Listeners::new(),
            db_waiter: Mutex::new(None),
            db_lock: tokio::sync::Mutex::new(()),
            db_timed_out_at: AtomicI64::new(0),
            send_failures: Mutex::new(HashSet::new()),
            gateway_refused: AtomicBool::new(false),
            gateway_rsa: Mutex::new(None),
            level2_ecb: RwLock::new(None),
            rx_datagrams: AtomicU64::new(0),
            rx_bytes: AtomicU64::new(0),
            gaps_skipped: AtomicU64::new(0),
            rtt_ms: AtomicI32::new(-1),
            ping_sent: Mutex::new(None),
            last_pong: Mutex::new(None),
        });
        let weak = Arc::downgrade(&s);
        let label = s.label.clone();
        std::thread::Builder::new().name(format!("p2p-{label}")).spawn(move || run_pump(weak, pump_socket))?;
        Ok(s)
    }

    // ---- state ----------------------------------------------------------------------------------

    pub fn peer(&self) -> Option<SocketAddr> { *self.peer.read().unwrap() }
    pub fn is_closed(&self) -> bool { self.closed.load(Ordering::Acquire) }
    pub fn is_connected(&self) -> bool { self.peer().is_some() && !self.is_closed() }
    pub fn has_level2_key(&self) -> bool { self.level2.read().unwrap().is_some() }
    pub fn close_reason(&self) -> Option<String> { self.close_reason.lock().unwrap().clone() }
    pub fn path(&self) -> Option<&'static str> { *self.path.lock().unwrap() }
    pub fn created_at_ms(&self) -> i64 { self.created_at_ms }
    pub fn connected_at_ms(&self) -> i64 { self.connected_at_ms.load(Ordering::Relaxed) }
    pub fn rtt_ms(&self) -> Option<i32> { let v = self.rtt_ms.load(Ordering::Relaxed); (v >= 0).then_some(v) }
    pub fn gateway_cipher_id(&self) -> Option<i32> { let v = self.gateway_cipher_id.load(Ordering::Relaxed); (v >= 0).then_some(v) }
    fn elapsed_ms(&self) -> u64 { self.created.elapsed().as_millis() as u64 }

    /// False when the station stopped answering our heartbeat for 15 s.
    pub fn path_answering(&self) -> bool {
        let last = self.last_peer_answer.load(Ordering::Relaxed);
        last == 0 || self.elapsed_ms().saturating_sub(last) < 15_000
    }

    /// How far the connect got, for the UI ("looking" | "punching" | "relay" | "securing" | "connected" | "closed").
    pub fn stage(&self) -> &'static str {
        if self.is_closed() { "closed" } else if self.peer().is_some() { if self.has_level2_key() { "connected" } else { "securing" } }
        else if self.relay_step.lock().unwrap().is_some() { "relay" } else if self.saw_lookup_addr.load(Ordering::Relaxed) { "punching" } else { "looking" }
    }

    fn lookup_progress(&self) -> String {
        let mut s = format!("LAN: {}", self.local_address.map(|a| a.to_string()).unwrap_or_else(|| "broadcast only".into()));
        match &self.cloud {
            None => s.push_str("; no cloud lookup (no DSK key or lookup servers)"),
            Some(_) => {
                s.push_str("; cloud: ");
                s.push_str(if !self.accepted.load(Ordering::Relaxed) { "the lookup servers didn't accept the request" }
                    else if self.saw_lookup_addr.load(Ordering::Relaxed) { "got the HomeBase's address, the NAT punch didn't connect" }
                    else { "accepted, no address yet" });
                s.push_str("; relay: ");
                s.push_str(self.relay_step.lock().unwrap().unwrap_or("not started"));
            }
        }
        s
    }

    /// Wait for the handshake.
    pub async fn await_connected(&self, timeout: Option<Duration>) -> Result<(), Error> {
        let t = timeout.unwrap_or(if self.cloud.is_some() { Duration::from_secs(40) } else { Duration::from_secs(20) });
        let mut rx = self.connected_tx.subscribe();
        let ok = tokio::time::timeout(t, rx.wait_for(|v| *v)).await.is_ok();
        if !ok {
            return Err(Error::Timeout(format!("HomeBase {} could not be reached in {} s ({})", crate::bytes::tail4(&self.station_sn), t.as_secs(), self.lookup_progress())));
        }
        if self.is_closed() { return Err(Error::Other(format!("session closed before connecting: {}", self.close_reason().unwrap_or_default()))); }
        Ok(())
    }

    /// Wait for the level-2 key; false when the station offers none (or it did not arrive in time).
    pub async fn await_level2(&self, timeout: Duration) -> bool {
        if self.has_level2_key() { return true; }
        let mut rx = self.level2_tx.subscribe();
        let r = tokio::time::timeout(timeout, rx.wait_for(|v| v.is_some())).await;
        match r { Ok(Ok(v)) => v.unwrap_or(false), _ => false }
    }

    // ---- listeners ------------------------------------------------------------------------------

    pub fn add_frame_listener(self: &Arc<Self>, l: FrameListener) -> ListenerGuard {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.frame_listeners.add(id, l);
        ListenerGuard { session: Arc::downgrade(self), id, kind: 0 }
    }
    pub fn add_gap_listener(self: &Arc<Self>, l: Hook) -> ListenerGuard {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.gap_listeners.add(id, l);
        ListenerGuard { session: Arc::downgrade(self), id, kind: 1 }
    }
    /// Called once when the session closes (immediately if it already has).
    pub fn add_close_listener(self: &Arc<Self>, l: Hook) -> ListenerGuard {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.close_listeners.add(id, l.clone());
        if self.is_closed() { self.close_listeners.remove(id); l(); }
        ListenerGuard { session: Arc::downgrade(self), id, kind: 2 }
    }

    /// Listen for the first frame `pick` accepts. Keep the guard alive while waiting.
    pub fn listen_once<T: Send + 'static>(self: &Arc<Self>, pick: impl Fn(&P2PFrame) -> Option<T> + Send + Sync + 'static) -> (ListenerGuard, tokio::sync::oneshot::Receiver<T>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let tx = Mutex::new(Some(tx));
        let g = self.add_frame_listener(Arc::new(move |f: &P2PFrame| {
            if let Some(v) = pick(f) { if let Some(t) = tx.lock().unwrap().take() { let _ = t.send(v); } }
        }));
        (g, rx)
    }

    // ---- sending --------------------------------------------------------------------------------

    fn send_to(&self, addr: SocketAddr, bytes: &[u8]) {
        if self.is_closed() { return; }
        if let Err(e) = self.socket.send_to(bytes, addr) {
            let key = format!("{addr} {:?}", e.kind());
            if !self.is_closed() && self.send_failures.lock().unwrap().insert(key) {
                let shown = if is_lan_addr(&addr) { addr.to_string() } else { "a public address".into() };
                (self.log)(&format!("[p2p {}] send to {shown} failed: {e}", self.label));
            }
        }
    }

    /// Frame and send one DATA datagram with the next sequence number; retransmitted until ACKed.
    fn send_data(&self, command_type: u16, body: &[u8], reliable: bool) -> bool {
        let Some(p) = self.peer() else { return false };
        let dg = {
            let mut st = self.send.lock().unwrap();
            let s = st.seq;
            st.seq = st.seq.wrapping_add(1);
            let mut payload = wire::command_header(s, command_type, wire::DT_DATA).to_vec();
            payload.extend_from_slice(body);
            let dg = wire::frame_message(wire::DATA, &payload);
            if reliable { let now = Instant::now(); st.unacked.insert(s, Unacked { datagram: dg.clone(), first: now, last: now }); }
            dg
        };
        self.send_to(p, &dg);
        true
    }

    pub fn send_command(&self, command_type: u16, channel: u8) -> bool { self.send_data(command_type, &wire::void_command_payload(channel), true) }

    pub fn send_string_command(&self, command_type: u16, value: &str, channel: u8) -> bool {
        self.send_data(command_type, &wire::string_command_payload(value, channel, Some(&self.level1_key), 1), true)
    }

    pub fn send_int_string(&self, command_type: u16, value: i32, value_sub: i32, s: &str, channel: u8, sign_code: u8) -> bool {
        let key = if sign_code == 0 { None } else { Some(self.level1_key.as_slice()) };
        self.send_data(command_type, &wire::int_string_command_payload(value, value_sub, s, channel, key, sign_code), true)
    }

    pub fn send_string_pair(&self, command_type: u16, a: &str, b: &str, channel: u8) -> bool {
        self.send_data(command_type, &wire::string_pair_command_payload(a, b, channel, Some(&self.level1_key), 1), true)
    }

    /// `[tag 16][nonce 12][u32 LE 0x01020300 + n][ciphertext]` (SDK `encryptLevel2`).
    fn encrypt_level2(&self, plain: &[u8]) -> Option<Vec<u8>> {
        let key = self.level2.read().unwrap().as_ref()?.key;
        let nonce = crypto::random_bytes(12);
        let (tag, ct) = crypto::gcm_seal(&key, &nonce, GCM_AAD, plain);
        let sub = {
            let mut st = self.send.lock().unwrap();
            let v = LEVEL2_SEQ_BASE.wrapping_add(st.level2_seq);
            st.level2_seq = st.level2_seq.wrapping_add(1);
            v
        };
        let mut out = Vec::with_capacity(32 + ct.len());
        out.extend_from_slice(&tag);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sub.to_le_bytes());
        out.extend_from_slice(&ct);
        Some(out)
    }

    pub fn send_raw_level2(&self, payload: &[u8], channel: u8, outer_cmd: u16, sign_code: u8, stream_id: u8) -> bool {
        let Some(body) = self.encrypt_level2(payload) else { return false };
        self.send_data(outer_cmd, &wire::raw_command_payload(&body, channel, sign_code, 8, 0, stream_id), true)
    }

    /// 1350 envelope `{account_id, cmd, mChannel, mValue3, payload}`, level-2 sealed (SDK `sendControlLevel2`).
    pub fn send_control_level2(&self, command: i32, channel: u8, payload: Value, m_value3: i32) -> bool {
        let v = j::json!({"account_id": self.admin_user_id, "cmd": command, "mChannel": channel, "mValue3": m_value3, "payload": payload});
        self.send_raw_level2(v.to_string().as_bytes(), channel, cmd::SET_PAYLOAD, 8, 0)
    }

    /// A media start/stop for a HomeBase-attached camera (SDK `sendMediaPayloadLevel2`): the 1350 envelope with
    /// `mValue3 = cmd`, level-2 sealed, on stream id `10 + (level2Seq & 127)` for a camera channel.
    pub fn send_media_payload_level2(&self, command: i32, channel: u8, payload: Value) -> bool {
        let v = j::json!({"account_id": self.admin_user_id, "cmd": command, "mChannel": channel, "mValue3": command, "payload": payload});
        let Some(body) = self.encrypt_level2(v.to_string().as_bytes()) else { return false };
        let stream_id = if channel == 255 || channel == 0 { 0 } else { 10 + (self.send.lock().unwrap().level2_seq & 127) as u8 };
        self.send_data(cmd::SET_PAYLOAD, &wire::raw_command_payload(&body, channel, 8, 8, 0, stream_id), true)
    }

    /// 1350 envelope, level-1 sealed (SDK `sendSetPayload`), for sessions without a level-2 key.
    pub fn send_set_payload_level1(&self, command: i32, payload: Value, channel: u8) -> bool {
        let v = j::json!({"account_id": self.admin_user_id, "cmd": command, "mChannel": channel, "mValue3": 0, "payload": payload});
        self.send_data(cmd::SET_PAYLOAD, &wire::string_command_payload(&v.to_string(), channel, Some(&self.level1_key), 1), true)
    }

    /// A 1700 control command `{commandType, data}` on the best available level.
    pub fn send_control(&self, command_type: i32, data: Value, channel: u8) -> bool {
        let json = j::json!({"commandType": command_type, "data": data}).to_string();
        if self.has_level2_key() { self.send_raw_level2(json.as_bytes(), channel, cmd::CONTROL_PAYLOAD, 8, 0) }
        else { self.send_string_command(cmd::CONTROL_PAYLOAD, &json, channel) }
    }

    /// CMD_DATABASE / CMD_DATABASE_IMAGE requests ride a level-1 string payload (or clear on cipher 0).
    fn send_database(&self, value: &str, channel: u8) -> bool {
        if !self.has_level2_key() && self.gateway_cipher_id() == Some(0) {
            let n = { let mut st = self.send.lock().unwrap(); st.clear_count = st.clear_count % 255 + 1; st.clear_count };
            self.send_data(cmd::SET_PAYLOAD, &wire::raw_command_payload(value.as_bytes(), channel, 0, 1, n, 0), true)
        } else {
            self.send_data(cmd::SET_PAYLOAD, &wire::string_command_payload(value, channel, Some(&self.level1_key), 1), true)
        }
    }

    /// The command's 4-byte result code, for frames that are one (SDK `commandResult`); None otherwise.
    pub fn result_code(f: &P2PFrame) -> Option<i32> {
        if f.command_id == cmd::VIDEO_FRAME || f.command_id == cmd::AUDIO_FRAME || f.json.is_some() { return None; }
        let padded = ((f.command_id == cmd::SET_PAYLOAD || f.command_id == cmd::CONTROL_PAYLOAD) && f.sign_code == 0 && f.data.len() == 132)
            // The camera on/off frame (1035) and rename (1217) are answered the same way.
            || ((f.command_id == 1035 || f.command_id == 1217) && f.data.len() == 132);
        if f.data.len() == 4 || padded { Some(i32le(&f.data, 0)) } else { None }
    }

    // ---- station database (one read at a time per session) --------------------------------------

    /// Read a station table: CMD_DATABASE (1306) inside a 1350 envelope `{account_id, cmd:1306, mChannel, mValue3:0,
    /// payload:{cmd: inner, table, payload: query, transaction}}`. The answer arrives in chunks; the first complete
    /// `{… "data": [...]}` object wins. A query with `res_unzip:0` is answered as one zlib stream, inflated here.
    pub async fn read_database(&self, table: Option<&str>, inner_cmd: i32, query: Option<Value>, timeout: Duration) -> Result<Vec<Value>, Error> {
        let _g = self.db_lock.lock().await;
        if !self.has_level2_key() { self.await_level2(Duration::from_secs(8)).await; }
        // The last read timed out: its answer may still be on the way. Let it pass before asking again.
        let quiet = self.db_timed_out_at.load(Ordering::Relaxed) + 1_500 - now_ms();
        if quiet > 0 { tokio::time::sleep(Duration::from_millis(quiet as u64)).await; }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<Vec<Value>, String>>();
        let acc = Arc::new(Mutex::new(DbAcc::default()));
        let acc2 = acc.clone();
        *self.db_waiter.lock().unwrap() = Some(Box::new(move |chunk: &[u8]| {
            let r = acc2.lock().unwrap().push(chunk);
            if let Some(r) = r { let _ = tx.send(r); }
        }));
        struct Clear<'a>(&'a P2PSession);
        impl Drop for Clear<'_> { fn drop(&mut self) { *self.0.db_waiter.lock().unwrap() = None; } }
        let _clear = Clear(self);

        let mut inner = serde_json::Map::new();
        inner.insert("cmd".into(), inner_cmd.into());
        if let Some(t) = table { inner.insert("table".into(), t.into()); }
        if let Some(q) = query { inner.insert("payload".into(), q); }
        inner.insert("transaction".into(), now_ms().to_string().into());
        let env = j::json!({"account_id": self.admin_user_id, "cmd": cmd::DATABASE, "mChannel": 255, "mValue3": 0, "payload": Value::Object(inner)});
        self.send_database(&env.to_string(), 255);
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() { break; }
            match tokio::time::timeout(left.min(Duration::from_millis(500)), rx.recv()).await {
                Ok(Some(Ok(rows))) => return Ok(rows),
                // A zlib stream that won't inflate isn't a refusal: the caller asks again for the plain answer.
                Ok(Some(Err(e))) if e.starts_with("zlib") => return Err(Error::Other(format!("{}: {e}", table.unwrap_or("table")))),
                Ok(Some(Err(e))) => return Err(Error::Other(format!("{} refused: {e}", table.unwrap_or("table")))),
                Ok(None) => break,
                Err(_) => {
                    // Every half second of quiet look at what's arrived ourselves (the last chunk may not end in a brace).
                    if let Some(r) = acc.lock().unwrap().try_now() {
                        return r.map_err(|e| Error::Other(format!("{} refused: {e}", table.unwrap_or("table"))));
                    }
                }
            }
        }
        self.db_timed_out_at.store(now_ms(), Ordering::Relaxed);
        Err(Error::Timeout(format!("the HomeBase sent no complete {}", table.unwrap_or("answer"))))
    }

    /// One stored image (CMD_DATABASE_IMAGE 1308): the answer is JSON `{file, content: base64}`.
    pub async fn request_image(self: &Arc<Self>, file: &str, timeout: Duration) -> Result<Vec<u8>, Error> {
        let want = file.to_string();
        let (_g, rx) = self.listen_once(move |f| {
            if f.command_id != cmd::DATABASE_IMAGE { return None; }
            let content = j::sr(f.j("content"))?;
            let name = j::sr(f.j("file")).unwrap_or("");
            if name.is_empty() || name == want { Some(crate::bytes::base64_lenient(content)) } else { None }
        });
        let env = j::json!({"account_id": self.admin_user_id, "cmd": cmd::DATABASE_IMAGE, "mChannel": 0, "payload": [{"file": file}], "transaction": file});
        self.send_database(&env.to_string(), 0);
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Some(b))) => Ok(b),
            Ok(Ok(None)) => Err(Error::Other("the station sent an unreadable image".into())),
            _ => Err(Error::Timeout("the station sent no image".into())),
        }
    }

    // ---- sessions that may not offer the GCM key (locks) ---------------------------------------

    /// The station refused level-2 (CMD_GATEWAYINFO answered -103).
    pub fn gateway_refused(&self) -> bool { self.gateway_refused.load(Ordering::Relaxed) }
    /// An RSA-kind CMD_GATEWAYINFO arrived (its key not opened yet).
    pub fn has_rsa_gateway(&self) -> bool { self.gateway_rsa.lock().unwrap().is_some() }
    pub fn has_ecb_key(&self) -> bool { self.level2_ecb.read().unwrap().is_some() }

    /// Open the AES-128-ECB level-2 key of an RSA-kind gateway answer with the cloud's RSA private key for its cipher
    /// (SDK `deriveLevel2KeyFromRsaGatewayInfo`). True when the key is held.
    pub async fn derive_ecb_key(&self) -> bool {
        if self.has_ecb_key() { return true; }
        let Some((cipher_id, gw)) = self.gateway_rsa.lock().unwrap().clone() else { return false };
        let Some(resolver) = self.resolver.clone() else { return false };
        let Some(rsa) = resolver(cipher_id, false).await.and_then(|k| k.rsa) else {
            (self.log)(&format!("[p2p {}] no RSA key for cipher {cipher_id}", self.label));
            return false;
        };
        match crypto::rsa_gateway_key(&gw, &rsa) {
            Some(k) => {
                *self.level2_ecb.write().unwrap() = Some(k);
                (self.log)(&format!("[p2p {}] level-2 set-payload key ready (RSA, cipher {cipher_id})", self.label));
                true
            }
            None => {
                (self.log)(&format!("[p2p {}] RSA gateway key could not be opened (cipher {cipher_id})", self.label));
                false
            }
        }
    }

    /// A 1350 set-payload sealed the way this session can (SDK `sendControlLevel2` with `clearOnRefusal`): the GCM
    /// key; else the RSA kind's AES-128-ECB key (sign code 2); else, on a station that refused level-2 and with
    /// `clear_on_refusal`, in the clear (`[01 00]`, sign code 0, body `{cmd, payload}` alone). False when none applies.
    pub fn send_set_payload_sealed(&self, command: i32, channel: u8, payload: Value, m_value3: i32, clear_on_refusal: bool) -> bool {
        if self.has_level2_key() {
            return self.send_control_level2(command, channel, payload, m_value3);
        }
        let ecb = *self.level2_ecb.read().unwrap();
        if let Some(k) = ecb {
            let v = j::json!({"account_id": self.admin_user_id, "cmd": command, "mChannel": channel, "mValue3": m_value3, "payload": payload});
            let body = crypto::aes_ecb(true, &k, &crypto::zero_pad16(v.to_string().as_bytes()));
            return self.send_data(cmd::SET_PAYLOAD, &wire::raw_command_payload(&body, channel, 2, 1, 0, 0), true);
        }
        if clear_on_refusal && self.gateway_refused() {
            let body = clear_set_payload_body(command, payload);
            return self.send_data(cmd::SET_PAYLOAD, &wire::raw_command_payload(body.as_bytes(), channel, 0, 1, 0, 0), true);
        }
        false
    }

    /// A station database write (CMD_DATABASE 1306 with an inner write command, sent like a read): waits for the JSON
    /// answer that echoes its transaction (or names its inner command) and returns its `mIntRet` (0 = done).
    pub async fn database_write(self: &Arc<Self>, inner_cmd: i32, table: Option<&str>, payload: Value, timeout: Duration) -> Result<i32, Error> {
        let _g = self.db_lock.lock().await;
        if !self.has_level2_key() {
            self.await_level2(Duration::from_secs(8)).await;
        }
        let transaction = now_ms().to_string();
        let tr = transaction.clone();
        let (_l, rx) = self.listen_once(move |f| {
            if f.command_id as i32 != cmd::DATABASE {
                return None;
            }
            let jv = f.json.as_ref()?;
            let ret = j::i(jv.get("mIntRet"))?;
            let same = j::sr(jv.get("transaction")) == Some(tr.as_str()) || j::i(jv.get("cmd")) == Some(inner_cmd);
            same.then_some(ret)
        });
        let env = j::json!({"account_id": self.admin_user_id, "cmd": cmd::DATABASE, "mChannel": 255, "mValue3": 0, "payload": database_write_inner(inner_cmd, table, payload, &transaction)});
        self.send_database(&env.to_string(), 255);
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(code)) => Ok(code),
            _ => Err(Error::Timeout(format!("no answer to database command {inner_cmd}"))),
        }
    }

    // ---- close ----------------------------------------------------------------------------------

    pub fn close(&self, reason: &str) {
        if self.closed.swap(true, Ordering::AcqRel) { return; }
        *self.close_reason.lock().unwrap() = Some(reason.to_string());
        if let Some(p) = self.peer() { let _ = self.socket.send_to(&wire::frame_message(wire::END, &[]), p); }
        if let Some(t) = &self.lan_turn { t.leave(); }
        self.connected_tx.send_replace(true);
        self.level2_tx.send_replace(Some(false));
        (self.log)(&format!("[p2p {}] closed: {reason} (connected: {}, level-2: {}, {} ms after start)", self.label, self.peer().is_some(), self.has_level2_key(), self.elapsed_ms()));
        let ls = self.close_listeners.snapshot();
        self.close_listeners.clear();
        for (_, l) in ls.iter() { l(); }
        self.frame_listeners.clear();
        self.gap_listeners.clear();
    }
}

/// The clear form's body: `{cmd, payload}` alone (no account id, channel or mValue3).
pub(crate) fn clear_set_payload_body(command: i32, payload: Value) -> String { j::json!({"cmd": command, "payload": payload}).to_string() }

/// The inner object of a database write: `{cmd, table?, payload, transaction}`.
pub(crate) fn database_write_inner(inner_cmd: i32, table: Option<&str>, payload: Value, transaction: &str) -> Value {
    let mut inner = serde_json::Map::new();
    inner.insert("cmd".into(), inner_cmd.into());
    if let Some(t) = table {
        inner.insert("table".into(), t.into());
    }
    inner.insert("payload".into(), payload);
    inner.insert("transaction".into(), transaction.into());
    Value::Object(inner)
}

fn is_lan_addr(a: &SocketAddr) -> bool { match a { SocketAddr::V4(v) => is_lan(v.ip()), _ => false } }

/// The database answer accumulated so far (pump thread), JSON text or a zlib stream.
#[derive(Default)]
struct DbAcc { text: Vec<u8>, chunks: u32, z: Option<flate2::Decompress>, zout: Vec<u8>, zdone: bool, zfail: bool }

impl DbAcc {
    fn push(&mut self, chunk: &[u8]) -> Option<Result<Vec<Value>, String>> {
        self.chunks += 1;
        if self.chunks == 1 && chunk.first() == Some(&0x78) { self.z = Some(flate2::Decompress::new(true)); }
        if let Some(z) = self.z.as_mut() {
            if self.zdone || self.zfail { return None; }
            let mut input = chunk;
            while !input.is_empty() {
                self.zout.reserve(64 * 1024);
                let before_in = z.total_in();
                let before_out = z.total_out();
                let st = z.decompress_vec(input, &mut self.zout, flate2::FlushDecompress::None);
                let used = (z.total_in() - before_in) as usize;
                input = &input[used..];
                match st {
                    Ok(flate2::Status::StreamEnd) => { self.zdone = true; break; }
                    Ok(_) => { if used == 0 && z.total_out() == before_out && self.zout.len() < self.zout.capacity() { break; } }
                    Err(e) => { self.zfail = true; return Some(Err(format!("zlib: {e}"))); }
                }
            }
            if self.zdone { return Some(first_table_rows(&String::from_utf8_lossy(&self.zout)).unwrap_or(Ok(Vec::new()))); }
            return None;
        }
        self.text.extend_from_slice(chunk);
        // Re-parsing everything on every chunk is quadratic on a big day: try only when this chunk could close the
        // object, or now and then in case it ends in padding.
        let end = chunk.iter().rposition(|&c| !matches!(c, 0 | 0x20 | 0x0A | 0x0D | 0x09));
        let may_close = end.map(|e| chunk[e] == b'}' || chunk[e] == b']').unwrap_or(false);
        if may_close || self.chunks % 16 == 0 { first_table_rows(&String::from_utf8_lossy(&self.text)) } else { None }
    }

    fn try_now(&mut self) -> Option<Result<Vec<Value>, String>> {
        if self.z.is_some() { return None; }
        if self.text.is_empty() { return None; }
        first_table_rows(&String::from_utf8_lossy(&self.text))
    }
}

/// The station database's chunked JSON answer (SDK `firstTableRows`): rows, a refusal code, or None (incomplete).
pub(crate) fn first_table_rows(text: &str) -> Option<Result<Vec<Value>, String>> {
    let b = text.as_bytes();
    let mut start = text.find('{');
    while let Some(st) = start {
        let end = closing_brace(b, st)?;
        if let Some(parsed) = j::parse(&text[st..=end]) {
            if let Some(ret) = j::i(parsed.get("mIntRet")) { if ret != 0 { return Some(Err(ret.to_string())); } }
            match parsed.get("data") {
                Some(Value::String(s)) if s == "[]" || s.is_empty() => return Some(Ok(Vec::new())),
                Some(Value::Array(a)) => return Some(Ok(a.clone())),
                _ => {}
            }
        }
        start = text[st + 1..].find('{').map(|i| i + st + 1);
    }
    None
}

fn closing_brace(b: &[u8], start: usize) -> Option<usize> {
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (i, &c) in b.iter().enumerate().skip(start) {
        if in_str {
            if esc { esc = false } else if c == b'\\' { esc = true } else if c == b'"' { in_str = false }
            continue;
        }
        match c { b'"' => in_str = true, b'{' => depth += 1, b'}' => { depth -= 1; if depth == 0 { return Some(i); } } _ => {} }
    }
    None
}

// =================================================================================================
// Pump

struct Pending { header: Option<wire::FrameHeader>, buf: Vec<u8>, filled: usize }

#[derive(Default)]
struct Relay { step: &'static str, step_at: Option<Instant>, relays: Vec<SocketAddrV4>, via: Option<SocketAddrV4>, mark: u32 }

struct PumpState {
    last_seq: [i32; 4],
    reorder: [HashMap<u16, Vec<u8>>; 4],
    reorder_deadline: [Instant; 4],
    pending: [Option<Pending>; 4],
    next_lookup: Instant,
    /// When this session first had its LAN lookup turn (the fast lookup cadence counts from then).
    lan_since: Option<Instant>,
    next_ping: Instant,
    connect_deadline: Instant,
    cloud_start: Instant,
    next_cloud: Instant,
    accepted_at: Option<Instant>,
    self_host: Option<Ipv4Addr>,
    subnet_broadcast: Option<Ipv4Addr>,
    relay: Option<Relay>,
    bad_relays: HashSet<Ipv4Addr>,
    /// The LAN shortcut in flight: (station address, when P2P_RDY went out). Cleared once the station answers.
    fast: Option<(SocketAddr, Instant)>,
    fast_failed: bool,
    peer_answered: bool,
    wrong_id_logged: bool,
    /// Video reorder measurements, logged every 30 s when anything happened (`EUFYX_REORDER_CAP` overrides the cap).
    rs: ReorderStats,
}

#[derive(Default)]
struct ReorderStats { since: Option<Instant>, holes: u32, filled: u32, wait_max_ms: u128, wait_sum_ms: u128, held_max: usize, by_cap: u32, by_deadline: u32, next_log: Option<Instant> }

fn reorder_cap() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| std::env::var("EUFYX_REORDER_CAP").ok().and_then(|v| v.parse().ok()).unwrap_or(128))
}

fn detect_self_host(towards: Ipv4Addr) -> Option<Ipv4Addr> {
    // The address the OS would route from; connect() on UDP sends nothing.
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((towards, 53)).ok()?;
    match s.local_addr().ok()? { SocketAddr::V4(a) if !a.ip().is_unspecified() => Some(*a.ip()), _ => None }
}

fn run_pump(weak: Weak<P2PSession>, socket: UdpSocket) {
    let now = Instant::now();
    let mut st = {
        let Some(s) = weak.upgrade() else { return };
        let lan_self = detect_self_host(s.local_address.unwrap_or(Ipv4Addr::new(8, 8, 8, 8)));
        let has_lan = lan_self.map(|a| is_lan(&a)).unwrap_or(true);
        let inet_self = detect_self_host(Ipv4Addr::new(8, 8, 8, 8));
        PumpState {
            last_seq: [-1; 4],
            reorder: Default::default(),
            reorder_deadline: [now; 4],
            pending: Default::default(),
            next_lookup: now,
            lan_since: None,
            next_ping: now,
            connect_deadline: now + Duration::from_secs(45),
            cloud_start: now + if !no_lan() && has_lan && s.local_address.is_some() { CLOUD_DELAY } else { Duration::ZERO },
            next_cloud: now,
            accepted_at: None,
            self_host: inet_self,
            // Subnet broadcast (assuming a /24, as home routers hand out): 255.255.255.255 isn't answered from this PC.
            subnet_broadcast: lan_self.filter(is_lan).map(|a| { let o = a.octets(); Ipv4Addr::new(o[0], o[1], o[2], 255) }),
            relay: None,
            bad_relays: HashSet::new(),
            fast: None,
            fast_failed: false,
            peer_answered: false,
            wrong_id_logged: false,
            rs: ReorderStats::default(),
        }
    };
    let mut buf = vec![0u8; 65536];
    let mut timeout_ms = 20u64;
    let mut next_timers = now;
    let mut stop_reason: Option<String> = None;
    loop {
        {
            let Some(s) = weak.upgrade() else { return };
            if s.is_closed() { return; }
            // Connected and nothing to retransmit or reorder: wake 5x a second instead of 50.
            let idle = s.peer().is_some() && st.fast.is_none() && st.reorder.iter().all(|r| r.is_empty()) && s.send.lock().unwrap().unacked.is_empty();
            let want = if idle { 200 } else { 20 };
            if want != timeout_ms { timeout_ms = want; let _ = socket.set_read_timeout(Some(Duration::from_millis(want))); }
            // Timers before the read too, so the first lookup goes out at once (not after a read timeout).
            let now = Instant::now();
            if now >= next_timers { next_timers = now + Duration::from_millis(10); timers(&s, &mut st, now); }
        }
        let got = socket.recv_from(&mut buf);
        let Some(s) = weak.upgrade() else { return };
        if s.is_closed() { return; }
        match got {
            Ok((n, SocketAddr::V4(from))) => on_datagram(&s, &mut st, &buf[..n], from),
            Ok(_) => {}
            Err(e) => match e.kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted => {}
                // Windows reports an ICMP "port unreachable" for an earlier send (the CHECK_CAM spray) as a reset
                // on the next receive: harmless.
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionRefused => {}
                _ => { stop_reason = Some(format!("receive loop failed: {e}")); }
            },
        }
        if let Some(r) = stop_reason.take() { s.close(&r); return; }
        let now = Instant::now();
        if now >= next_timers {
            next_timers = now + Duration::from_millis(10);
            timers(&s, &mut st, now);
        }
    }
}

fn timers(s: &Arc<P2PSession>, st: &mut PumpState, now: Instant) {
    // The LAN shortcut wasn't acknowledged: forget the peer and take the standard path.
    if let Some((addr, at)) = st.fast {
        if !st.peer_answered && now.duration_since(at) >= FAST_FALLBACK {
            (s.log)(&format!("[p2p {}] no answer to P2P_RDY in {} ms: falling back to CHECK_CAM", s.label, FAST_FALLBACK.as_millis()));
            st.fast = None;
            st.fast_failed = true;
            *s.peer.write().unwrap() = None;
            *s.path.lock().unwrap() = None;
            {
                let mut ss = s.send.lock().unwrap();
                ss.unacked.clear();
                ss.seq = 0;
            }
            begin_check_cam(s, addr);
        }
    }
    let Some(p) = s.peer() else {
        // Asked on every tick, so a session that stops looking gives up its turn at once.
        if !no_lan() && s.lan_turn.as_ref().is_none_or(|t| t.may_look(now)) {
            let since = *st.lan_since.get_or_insert(now);
            if now >= st.next_lookup {
                // Fast at first (a LAN answer takes milliseconds), then the SDK's 1 s cadence.
                st.next_lookup = now + if now.duration_since(since) < Duration::from_secs(2) { Duration::from_millis(100) } else { Duration::from_secs(1) };
                send_lan_lookups(s, st);
            }
        }
        // The remote path never waits for a turn.
        send_cloud_lookups(s, st, now);
        if now > st.connect_deadline { s.close(&format!("not reachable within 45 s ({})", s.lookup_progress())); }
        return;
    };
    if now >= st.next_ping {
        st.next_ping = now + Duration::from_secs(5);
        *s.ping_sent.lock().unwrap() = Some(now);
        let pong = s.last_pong.lock().unwrap().clone().unwrap_or_default();
        s.send_to(p, &wire::frame_message(wire::PING, &pong));
    }
    // Retransmit our unacknowledged commands every 150 ms, for up to 3 s.
    let mut resend = Vec::new();
    {
        let mut ss = s.send.lock().unwrap();
        ss.unacked.retain(|_, u| {
            if now.duration_since(u.first) > Duration::from_secs(3) { return false; }
            if now.duration_since(u.last) >= Duration::from_millis(150) { u.last = now; resend.push(u.datagram.clone()); }
            true
        });
    }
    for d in resend { s.send_to(p, &d); }
    for dt in 0..4 { if !st.reorder[dt].is_empty() && now >= st.reorder_deadline[dt] { if dt == wire::DT_VIDEO as usize { st.rs.by_deadline += 1; } abandon_hole(s, st, dt); } }
    if st.rs.holes > 0 && st.rs.next_log.is_none_or(|t| now >= t) {
        let r = &st.rs;
        if r.next_log.is_some() {
            (s.log)(&format!("[p2p {}] video reorder (cap {}): {} holes, {} filled (avg {} ms, max {} ms), most held {}, given up {} at the cap, {} at the deadline",
                s.label, reorder_cap(), r.holes, r.filled, if r.filled > 0 { r.wait_sum_ms / r.filled as u128 } else { 0 }, r.wait_max_ms, r.held_max, r.by_cap, r.by_deadline));
            let keep = st.rs.since;
            st.rs = ReorderStats { since: keep, ..Default::default() };
        }
        st.rs.next_log = Some(now + Duration::from_secs(30));
    }
}

fn send_lan_lookups(s: &Arc<P2PSession>, st: &PumpState) {
    let msg = wire::frame_message(wire::LOCAL_LOOKUP, &[0, 0]);
    s.send_to(SocketAddr::from((Ipv4Addr::BROADCAST, wire::LOCAL_LOOKUP_PORT)), &msg);
    if let Some(b) = st.subnet_broadcast { s.send_to(SocketAddr::from((b, wire::LOCAL_LOOKUP_PORT)), &msg); }
    if let Some(a) = s.local_address { s.send_to(SocketAddr::from((a, wire::LOCAL_LOOKUP_PORT)), &msg); }
}

fn send_cloud_lookups(s: &Arc<P2PSession>, st: &mut PumpState, now: Instant) {
    let Some(c) = &s.cloud else { return };
    if s.peer().is_some() || now < st.cloud_start || now < st.next_cloud { return; }
    st.next_cloud = now + Duration::from_secs(1);
    let port = s.socket.local_addr().map(|a| a.port()).unwrap_or(0);
    let msg = match st.self_host {
        Some(h) => wire::frame_message(wire::LOOKUP_WITH_KEY, &wire::lookup_with_key_payload(&s.p2p_did, h, port, &c.dsk_key)),
        None => wire::frame_message(wire::LOOKUP_WITH_KEY2, &wire::lookup_with_key2_payload(&s.p2p_did, &c.dsk_key)),
    };
    for srv in &c.servers { s.send_to(SocketAddr::V4(*srv), &msg); }
    // No direct path a while after the servers accepted the request: also try a relay.
    if st.relay.is_none() && st.accepted_at.map(|a| now.duration_since(a) > RELAY_AFTER).unwrap_or(false) {
        st.relay = Some(Relay { step: "list", step_at: Some(now), ..Default::default() });
        *s.relay_step.lock().unwrap() = Some("list");
        (s.log)(&format!("[p2p {}] no direct path yet: trying a eufy relay", s.label));
    }
    // A relay handshake that's stuck: start over, with another relay.
    let stuck = st.relay.as_ref().map(|r| r.step != "list" && r.step_at.map(|t| now.duration_since(t) > RELAY_STEP_TIMEOUT).unwrap_or(false)).unwrap_or(false);
    if stuck {
        let r = st.relay.take().unwrap();
        if let Some(v) = r.via { st.bad_relays.insert(*v.ip()); }
        (s.log)(&format!("[p2p {}] relay stuck at {}: starting over", s.label, r.step));
        st.relay = Some(Relay { step: "list", step_at: Some(now), ..Default::default() });
        *s.relay_step.lock().unwrap() = Some("list");
    }
    send_relay(s, st);
}

fn send_relay(s: &Arc<P2PSession>, st: &PumpState) {
    let (Some(r), Some(c)) = (&st.relay, &s.cloud) else { return };
    if s.peer().is_some() { return; }
    match r.step {
        "list" => {
            let m = wire::frame_message(wire::LOOKUP_WITH_KEY2, &wire::lookup_with_key2_payload(&s.p2p_did, &c.dsk_key));
            for srv in &c.servers { s.send_to(SocketAddr::V4(*srv), &m); }
        }
        "hello" => { let m = wire::frame_message(wire::RLY_HELLO, &[]); for a in &r.relays { s.send_to(SocketAddr::V4(*a), &m); } }
        "port" => if let Some(v) = r.via { s.send_to(SocketAddr::V4(v), &wire::frame_message(wire::RLY_PORT, &[])); },
        "request" => if let Some(v) = r.via {
            let m = wire::frame_message(wire::RLY_REQ, &wire::relay_request_payload(&s.p2p_did, *v.ip(), v.port(), r.mark));
            for srv in &c.servers { s.send_to(SocketAddr::V4(*srv), &m); }
        },
        _ => {}
    }
}

fn on_relay_message(s: &Arc<P2PSession>, st: &mut PumpState, ty: u8, b: &[u8], from: SocketAddrV4) {
    if s.peer().is_some() { return; }
    let bad = st.bad_relays.clone();
    let Some(r) = st.relay.as_mut() else { return };
    match ty {
        wire::R_LIST_REQ_ACK => {
            if r.step != "list" && r.step != "hello" { return; }
            for (h, pt) in wire::parse_relay_list(b) {
                let a = SocketAddrV4::new(h, pt);
                if !r.relays.contains(&a) && !bad.contains(&h) { r.relays.push(a); }
            }
            if !r.relays.is_empty() { r.step = "hello"; }
        }
        wire::R_RLY_HELLO_ACK => {
            if r.step != "hello" || !r.relays.contains(&from) { return; }
            r.via = Some(from);
            r.step = "port";
        }
        wire::R_RLY_PORT_ACK => {
            let Some(v) = r.via else { return };
            if r.step != "port" || b.len() < 10 { return; }
            r.mark = u32be(b, 4);
            r.via = Some(SocketAddrV4::new(*v.ip(), u16be(b, 8) as u16));
            r.step = "request";
        }
        _ => return,
    }
    r.step_at = Some(Instant::now());
    *s.relay_step.lock().unwrap() = Some(r.step);
    (s.log)(&format!("[p2p {}] relay: {}", s.label, r.step));
    send_relay(s, st);
}

fn on_datagram(s: &Arc<P2PSession>, st: &mut PumpState, b: &[u8], from: SocketAddrV4) {
    if b.len() < 4 || b[0] != 0xF1 { return; }
    s.rx_datagrams.fetch_add(1, Ordering::Relaxed);
    s.rx_bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
    let ty = b[1];
    let p = s.peer();
    let from_sa = SocketAddr::V4(from);
    if debug_p2p() && (p.is_none() || st.fast.is_some()) {
        let shown = if is_lan(from.ip()) { from.to_string() } else { "public".into() };
        (s.log)(&format!("[p2p {}] <<< {shown} type={ty:02x} len={} +{} ms", s.label, b.len(), s.elapsed_ms()));
    }
    let from_peer = p == Some(from_sa);
    if from_peer && matches!(ty, wire::R_PONG | wire::R_ACK | wire::R_DATA) {
        if ty != wire::R_DATA { s.last_peer_answer.store(s.elapsed_ms().max(1), Ordering::Relaxed); }
        if !st.peer_answered {
            st.peer_answered = true;
            if st.fast.take().is_some() {
                (s.log)(&format!("[p2p {}] LAN shortcut answered after {} ms", s.label, s.elapsed_ms()));
                s.connected_tx.send_replace(true);
            }
        }
    }
    if force_relay() && matches!(ty, wire::R_LOCAL_LOOKUP_RESP | wire::R_CAM_ID | wire::R_LOOKUP_ADDR) && p.is_none() {
        if ty == wire::R_LOOKUP_ADDR { s.saw_lookup_addr.store(true, Ordering::Relaxed); }
        return;
    }
    match ty {
        wire::R_LOCAL_LOOKUP_RESP => if p.is_none() {
            // A broadcast can reach other stations: only ours (its P2P id is in the answer).
            if b.len() >= 24 && b[4..24] != s.did_buf {
                if !st.wrong_id_logged { st.wrong_id_logged = true; (s.log)(&format!("[p2p {}] lookup answer from {from} carries another station's id: ignored", s.label)); }
                return;
            }
            if let Some(t) = &s.lan_turn {
                // Another of our sessions has this port (lookups answered together get the same one): answering it
                // would only lead to a 500 ms wait and CHECK_CAM to a dead port. Keep looking, at the fast cadence.
                if !t.claim(from_sa) {
                    (s.log)(&format!("[p2p {}] lookup answer names a port another session has: looking again", s.label));
                    st.lan_since = Some(Instant::now());
                    return;
                }
                t.done();
            }
            if fast_enabled() && !st.fast_failed && is_lan(from.ip()) {
                // P2P_RDY with the CHECK_CAM payload, to the port the answer came from; the session counts as up once
                // the station acknowledges our GATEWAYINFO (or ping).
                s.send_to(from_sa, &wire::frame_message(wire::P2P_RDY, &wire::check_cam_payload(&s.p2p_did)));
                st.fast = Some((from_sa, Instant::now()));
                st.peer_answered = false;
                on_connected(s, st, from_sa, false);
            } else {
                begin_check_cam(s, from_sa);
            }
        },
        wire::R_CAM_ID => if p.is_none() || st.fast.is_some() {
            if st.fast.take().is_some() { s.connected_tx.send_replace(true); }
            else { on_connected(s, st, from_sa, true); }
        },
        wire::R_PING => s.send_to(from_sa, &wire::frame_message(wire::PONG, &[])),
        wire::R_PONG => {
            *s.last_pong.lock().unwrap() = if b.len() > 4 { Some(b[4..].to_vec()) } else { None };
            if from_peer {
                if let Some(sent) = s.ping_sent.lock().unwrap().take() { s.rtt_ms.store(sent.elapsed().as_millis() as i32, Ordering::Relaxed); }
            }
        }
        wire::R_ACK => on_ack(s, b),
        wire::R_DATA => if from_peer { on_data(s, st, b) },
        wire::R_END => if from_peer { s.close("the station ended the session (END)") },
        wire::R_LOOKUP_ADDR => if p.is_none() && b.len() >= 12 {
            let (h, pt) = wire::read_address(b, 4);
            if !h.is_unspecified() {
                if !s.saw_lookup_addr.swap(true, Ordering::Relaxed) { (s.log)(&format!("[p2p {}] lookup server answered with the HomeBase's public address", s.label)); }
                begin_check_cam(s, SocketAddr::from((h, pt)));
            }
        },
        wire::R_P2P_REQ_ACK => if p.is_none() && st.accepted_at.is_none() && b.len() > 4 && b[4] == 0 {
            st.accepted_at = Some(Instant::now());
            s.accepted.store(true, Ordering::Relaxed);
        },
        wire::R_LIST_REQ_ACK | wire::R_RLY_HELLO_ACK | wire::R_RLY_PORT_ACK | wire::R_RLY_REQ_ACK => on_relay_message(s, st, ty, b, from),
        // A relay endpoint to register with: answer with RLY_PKTs carrying its handle.
        wire::R_RLY_TO => if p.is_none() && b.len() >= 24 {
            let (h, pt) = wire::read_address(b, 4);
            if !h.is_unspecified() {
                let m = wire::frame_message(wire::RLY_PKT, &wire::relay_packet_payload(u32be(b, 20), &s.p2p_did));
                for _ in 0..4 { s.send_to(SocketAddr::from((h, pt)), &m); }
            }
        },
        // The relay has a path to the station: the relay is our peer from here.
        wire::R_RLY_RDY => if p.is_none() && b.len() >= 24 && b[4..24] == s.did_buf {
            *s.path.lock().unwrap() = Some("relay");
            on_connected(s, st, from_sa, true);
        },
        _ => {}
    }
}

fn begin_check_cam(s: &Arc<P2PSession>, addr: SocketAddr) {
    let msg = wire::frame_message(wire::CHECK_CAM, &wire::check_cam_payload(&s.p2p_did));
    s.send_to(addr, &msg);
    let port = addr.port() as i32;
    for pt in port - 3..=port + 3 {
        if pt != port && (1..=65535).contains(&pt) { s.send_to(SocketAddr::new(addr.ip(), pt as u16), &msg); }
    }
}

fn on_connected(s: &Arc<P2PSession>, st: &mut PumpState, addr: SocketAddr, signal: bool) {
    {
        let mut path = s.path.lock().unwrap();
        if path.is_none() { *path = Some(if is_lan_addr(&addr) { "LAN" } else { "direct" }); }
    }
    *s.peer.write().unwrap() = Some(addr);
    if let Some(t) = &s.lan_turn { t.done(); }
    s.connected_at_ms.store(now_ms(), Ordering::Relaxed);
    s.last_peer_answer.store(s.elapsed_ms().max(1), Ordering::Relaxed);
    let path = s.path().unwrap_or("?");
    let shown = if path == "LAN" { addr.to_string() } else { "a public address".into() };
    (s.log)(&format!("[p2p {}] {} ({path}) to {shown} after {} ms", s.label, if signal { "connected" } else { "LAN shortcut sent" }, s.elapsed_ms()));
    s.send_command(cmd::GATEWAYINFO, 255);
    *s.ping_sent.lock().unwrap() = Some(Instant::now());
    let pong = s.last_pong.lock().unwrap().clone().unwrap_or_default();
    s.send_to(addr, &wire::frame_message(wire::PING, &pong));
    st.next_ping = Instant::now() + Duration::from_secs(5);
    if s.resolver.is_none() { s.level2_tx.send_replace(Some(false)); }
    if signal { s.connected_tx.send_replace(true); }
}

fn on_ack(s: &P2PSession, b: &[u8]) {
    if b.len() < 8 || b[4] != 0xD1 || b[5] != wire::DT_DATA { return; }
    let count = u16be(b, 6) as usize;
    let mut ss = s.send.lock().unwrap();
    let mut i = 0;
    while i < count && 10 + 2 * i <= b.len() { ss.unacked.remove(&(u16be(b, 8 + 2 * i) as u16)); i += 1; }
}

// ---- inbound DATA: ack, order, reassemble -------------------------------------------------------

fn reorder_window(dt: usize) -> Duration { Duration::from_millis(if dt == wire::DT_VIDEO as usize { 700 } else { 250 }) }

fn on_data(s: &Arc<P2PSession>, st: &mut PumpState, b: &[u8]) {
    if b.len() < 8 { return; }
    let dt = (b[5] & 3) as usize;
    let seq = u16be(b, 6) as u16;
    if let Some(p) = s.peer() { s.send_to(p, &wire::frame_message(wire::ACK, &wire::ack_payload(b[5], seq))); }
    let prev = st.last_seq[dt];
    // Nothing seen yet: the station counts from 0, so an early later piece leaves a hole for 0..s-1.
    let advance: i32 = if prev < 0 { if seq < 64 { seq as i32 + 1 } else { 1 } } else { (seq as i32 - prev) & 0xffff };
    if advance == 0 { return; }
    if advance > 32768 {
        if 65536 - advance <= 1024 { return; } // a stale retransmit
        // The station restarted its sequence.
        st.reorder[dt].clear();
        st.pending[dt] = None;
        if dt == wire::DT_VIDEO as usize { video_gap(s); }
        st.last_seq[dt] = seq as i32;
        reassemble(s, st, dt, &b[8..]);
        return;
    }
    if advance == 1 {
        st.last_seq[dt] = seq as i32;
        reassemble(s, st, dt, &b[8..]);
        drain_reorder(s, st, dt);
        return;
    }
    st.reorder[dt].entry(seq).or_insert_with(|| b[8..].to_vec());
    if dt == wire::DT_VIDEO as usize {
        if st.rs.since.is_none() { st.rs.since = Some(Instant::now()); st.rs.holes += 1; }
        st.rs.held_max = st.rs.held_max.max(st.reorder[dt].len());
    }
    if st.reorder[dt].len() > reorder_cap() { if dt == wire::DT_VIDEO as usize { st.rs.by_cap += 1; } abandon_hole(s, st, dt); return; }
    if st.reorder[dt].len() == 1 { st.reorder_deadline[dt] = Instant::now() + reorder_window(dt); }
}

fn drain_reorder(s: &Arc<P2PSession>, st: &mut PumpState, dt: usize) {
    if st.reorder[dt].is_empty() { return; }
    loop {
        let next = ((st.last_seq[dt] + 1) & 0xffff) as u16;
        let Some(body) = st.reorder[dt].remove(&next) else { break };
        st.last_seq[dt] = next as i32;
        reassemble(s, st, dt, &body);
    }
    if !st.reorder[dt].is_empty() { st.reorder_deadline[dt] = Instant::now() + reorder_window(dt); }
    else if dt == wire::DT_VIDEO as usize {
        if let Some(t) = st.rs.since.take() {
            let w = t.elapsed().as_millis();
            st.rs.filled += 1;
            st.rs.wait_sum_ms += w;
            st.rs.wait_max_ms = st.rs.wait_max_ms.max(w);
        }
    }
}

fn abandon_hole(s: &Arc<P2PSession>, st: &mut PumpState, dt: usize) {
    if st.reorder[dt].is_empty() { return; }
    s.gaps_skipped.fetch_add(1, Ordering::Relaxed);
    st.pending[dt] = None;
    if dt == wire::DT_VIDEO as usize { video_gap(s); }
    let last = st.last_seq[dt];
    let earliest = *st.reorder[dt].keys().min_by_key(|&&k| (k as i32 - last) & 0xffff).unwrap();
    st.last_seq[dt] = (earliest as i32 - 1) & 0xffff;
    let video = dt == wire::DT_VIDEO as usize;
    if video { st.rs.since = None; }
    drain_reorder(s, st, dt);
    if video && !st.reorder[dt].is_empty() { st.rs.since = Some(Instant::now()); }
}

fn video_gap(s: &P2PSession) { for (_, l) in s.gap_listeners.snapshot().iter() { l(); } }

fn reassemble(s: &Arc<P2PSession>, st: &mut PumpState, dt: usize, b: &[u8]) {
    let mut b = b;
    if let Some(mut p) = st.pending[dt].take() {
        match p.header {
            None => {
                // A frame header cut by the datagram boundary: join it with this datagram.
                let mut joined = std::mem::take(&mut p.buf);
                joined.truncate(p.filled);
                joined.extend_from_slice(b);
                reassemble_from(s, st, dt, &joined);
                return;
            }
            Some(h) => {
                let need = h.bytes_to_read - p.filled;
                let take = need.min(b.len());
                p.buf[p.filled..p.filled + take].copy_from_slice(&b[..take]);
                p.filled += take;
                b = &b[take..];
                if p.filled < h.bytes_to_read { st.pending[dt] = Some(p); return; }
                handle_frame(s, &h, p.buf, dt as u8);
            }
        }
    }
    reassemble_from(s, st, dt, b);
}

fn reassemble_from(s: &Arc<P2PSession>, st: &mut PumpState, dt: usize, b: &[u8]) {
    let mut off = 0;
    while b.len() - off >= wire::FRAME_HEADER && wire::is_frame_start(&b[off..]) {
        let h = wire::parse_frame_header(&b[off..]);
        let avail = b.len() - off - wire::FRAME_HEADER;
        if h.bytes_to_read > 8 * 1024 * 1024 { return; }
        let body_at = off + wire::FRAME_HEADER;
        if avail < h.bytes_to_read {
            let mut buf = vec![0u8; h.bytes_to_read];
            buf[..avail].copy_from_slice(&b[body_at..]);
            st.pending[dt] = Some(Pending { header: Some(h), buf, filled: avail });
            return;
        }
        handle_frame(s, &h, b[body_at..body_at + h.bytes_to_read].to_vec(), dt as u8);
        off = body_at + h.bytes_to_read;
    }
    let rest = b.len() - off;
    if rest > 0 && rest < wire::FRAME_HEADER && wire::is_magic_prefix(&b[off..]) {
        st.pending[dt] = Some(Pending { header: None, buf: b[off..].to_vec(), filled: rest });
    }
}

// ---- frame handling -----------------------------------------------------------------------------

fn handle_frame(s: &Arc<P2PSession>, h: &wire::FrameHeader, payload: Vec<u8>, dt: u8) {
    let is_media = h.command_id == cmd::VIDEO_FRAME || h.command_id == cmd::AUDIO_FRAME;
    let mut data: Option<Vec<u8>> = None;
    let mut opened_level2 = false;
    if !is_media {
        let gcm = s.level2.read().unwrap().as_ref().map(|l| l.gcm.clone());
        if (h.sign_code == 2 || h.sign_code == 8) && gcm.is_some() {
            if let Some(d) = decrypt_level2(&payload, h.sign_code, gcm.as_ref().unwrap()) { data = Some(d); opened_level2 = true; }
        } else if h.sign_code > 0 && !payload.is_empty() && payload.len() % 16 == 0 {
            // Sign code 2 without a GCM key: the RSA kind's AES-128-ECB level-2 key, when one was opened.
            let ecb = if h.sign_code == 2 { *s.level2_ecb.read().unwrap() } else { None };
            data = Some(match ecb { Some(k) => crypto::aes_ecb(false, &k, &payload), None => crypto::aes_ecb(false, &s.level1_key, &payload) });
        }
    }
    if h.command_id == cmd::GATEWAYINFO && h.sign_code <= 1 {
        if !s.has_level2_key() && !s.level2_negotiating.load(Ordering::Relaxed) {
            (s.log)(&format!("[p2p {}] gateway info v{} after {} ms", s.label, h.version, s.elapsed_ms()));
        }
        on_gateway_info(s, data.as_deref().unwrap_or(&payload), h.version);
    }
    if h.command_id as i32 == cmd::DATABASE {
        let chunk: Option<Vec<u8>> = if opened_level2 { data.clone() } else if h.sign_code > 0 {
            let n = payload.len() - payload.len() % 16;
            (n >= 16).then(|| crypto::aes_ecb(false, &s.level1_key, &payload[..n]))
        } else if s.gateway_cipher_id() == Some(0) { Some(payload.clone()) } else { None };
        if let Some(c) = chunk { if let Some(w) = s.db_waiter.lock().unwrap().as_mut() { w(&c); } }
    }
    let body: &[u8] = data.as_deref().unwrap_or(&payload);
    let json = if !is_media && body.first() == Some(&b'{') { j::parse(&c_string(body)) } else { None };
    if h.command_id == cmd::GET_DEVICE_PING && dt == wire::DT_CONTROL && h.channel == 0 && payload.len() == 8 && payload.iter().all(|&x| x == 0) {
        let admin = s.admin_user_id.clone();
        s.send_int_string(cmd::GET_DEVICE_PING, 0, 0, &admin, h.channel, 0);
    }
    let (data, raw_body) = match data { Some(d) => (d, Some(payload)), None => (payload, None) };
    let frame = P2PFrame { command_id: h.command_id, channel: h.channel, sign_code: h.sign_code, version: h.version, data_type: dt, data, raw_body, json };
    for (_, l) in s.frame_listeners.snapshot().iter() { l(&frame); }
}

fn decrypt_level2(payload: &[u8], sign_code: u8, gcm: &GcmKey) -> Option<Vec<u8>> {
    let ct_off = if sign_code == 8 { 32 } else { 28 };
    if payload.len() < ct_off { return None; }
    gcm.open(&payload[16..28], GCM_AAD, &payload[..16], &payload[ct_off..])
}

fn on_gateway_info(s: &Arc<P2PSession>, data: &[u8], version: u8) {
    if s.has_level2_key() || s.level2_negotiating.load(Ordering::Relaxed) { return; }
    let Some(resolver) = s.resolver.clone() else { return };
    if data.len() >= 4 && i32le(data, 0) == -103 {
        (s.log)(&format!("[p2p {}] gateway info refused level-2", s.label));
        s.gateway_refused.store(true, Ordering::Relaxed);
        s.level2_tx.send_replace(Some(false));
        return;
    }
    if version != 8 {
        // The RSA (v≠8) variant only keys set-payloads; HomeBase 3 answers v8 as well. Kept for whoever needs it (a
        // lock's TRANSFER_PAYLOAD): opening it costs a cloud key lookup, so it isn't done here.
        let cipher_id = if data.len() >= 2 { crate::bytes::u16le(data, 0) as i32 } else { 0 };
        *s.gateway_rsa.lock().unwrap() = Some((cipher_id, data.to_vec()));
        return;
    }
    let cipher_id = if data.len() >= 2 { crate::bytes::u16le(data, 0) as i32 } else { 0 };
    s.gateway_cipher_id.store(cipher_id, Ordering::Relaxed);
    s.level2_negotiating.store(true, Ordering::Relaxed);
    let gw = data.to_vec();
    let s2 = s.clone();
    s.rt.spawn(async move {
        let s = s2;
        // The envelope carries an HMAC (bytes 97..129): with it, a key that doesn't fit (a kept one gone stale) is
        // noticed here rather than as a session whose every command is sealed with a wrong key.
        let has_mac = gw.len() >= 4 + 129;
        let derive = |ecc: Option<&str>, verify: bool| -> Option<[u8; 32]> {
            let secret = crypto::ec_private_from_hex(ecc?)?;
            if gw.len() < 4 + 97 { return None; }
            let plain = crypto::ecies_unwrap(&gw[4..4 + (gw.len() - 4).min(129)], &secret, verify, false)?;
            if plain.len() < 32 { return None; }
            let mut key = [0u8; 32];
            key.copy_from_slice(&plain[..32]);
            Some(key)
        };
        let mut ecc = resolver(cipher_id, false).await.and_then(|k| k.ecc);
        let mut key = derive(ecc.as_deref(), has_mac);
        if key.is_none() {
            // The key held (perhaps kept from an earlier run) didn't open it: ask the cloud again, once; and should the
            // cloud's own key not pass the check either, take it unchecked as before.
            if ecc.is_some() { (s.log)(&format!("[p2p {}] the cipher key held doesn't fit cipher {cipher_id}: asking the cloud again", s.label)); }
            ecc = resolver(cipher_id, true).await.and_then(|k| k.ecc);
            key = derive(ecc.as_deref(), has_mac).or_else(|| derive(ecc.as_deref(), false));
        }
        let ok = match key {
            Some(key) => {
                let gcm = Arc::new(GcmKey::new(&key).unwrap());
                *s.level2.write().unwrap() = Some(Level2 { key, gcm });
                (s.log)(&format!("[p2p {}] level-2 key ready (cipher {cipher_id}) after {} ms", s.label, s.elapsed_ms()));
                // The SDK asks for the station's param table once level-2 is up.
                s.send_raw_level2(&STATION_TABLE_QUERY, 0, cmd::CAMERA_INFO, 8, 0);
                true
            }
            None => { (s.log)(&format!("[p2p {}] no usable level-2 key (cipher {cipher_id})", s.label)); false }
        };
        s.level2_negotiating.store(false, Ordering::Relaxed);
        s.level2_tx.send_replace(Some(ok));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_rows() {
        let t = r#"junk {"mIntRet":0,"data":[{"a":1},{"b":"}"}]} trailing"#;
        let rows = first_table_rows(t).unwrap().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(first_table_rows(r#"{"data":[{"a":1}"#).is_none());
        assert_eq!(first_table_rows(r#"{"mIntRet":-5}"#).unwrap().unwrap_err(), "-5");
        assert!(first_table_rows(r#"{"data":"[]"}"#).unwrap().unwrap().is_empty());
    }

    #[test]
    fn zlib_answer() {
        use std::io::Write;
        let text = br#"{"mIntRet":0,"data":[{"table_name":"x","payload":[]}]}"#;
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(text).unwrap();
        let mut z = e.finish().unwrap();
        z.resize(z.len().div_ceil(16) * 16, 0); // level-1 zero padding
        let mut acc = DbAcc::default();
        let (a, b) = z.split_at(z.len() / 2);
        assert!(acc.push(a).is_none());
        let rows = acc.push(b).unwrap().unwrap();
        assert_eq!(rows.len(), 1);
    }
}
