//! T8506 smart locks: lock / unlock and the auto-lock setting, ported from @mega-yfue/eufy-sdk (`transport/ff09.js`,
//! `P2PCommandRouter.sendFf09Actuate` / `sendFf09Autolock` / `getAutoLockState`).
//!
//! Each lock is its own station (its own P2P session, its own serial as the station), on battery: a session is opened
//! for one action and closed after it, never kept.
//!
//! The command is an `ff09` frame carried in the 1350 SET_PAYLOAD envelope as inner cmd 1940 (TRANSFER_PAYLOAD),
//! payload `{apiCommand, lock_payload: <frame hex>, seq_num, time}`, sent five times 200 ms apart (the SDK's
//! `DIRECT_CMD_SENDS`; the frame is the same each time, the lock acts on it once). How the envelope is sealed follows
//! the lock's CMD_GATEWAYINFO answer: the level-2 GCM key; the RSA kind's AES-128-ECB key; or, when it refuses level-2
//! (the SDK's `CLEAR_FF09_MODELS` = T8506), in the clear.
//!
//! The `ff09` frame: `ff 09 | u16le size | 03 00 02 | u16be(0x4000 | code) | AES-128-CBC(PKCS#7) of a zero-padded TLV
//! | xor of all the bytes before`. Key = ascii(admin_user_id[-12:]) ++ u32be(time), iv = the lock's serial (zero-padded
//! to 16). `time` = unix seconds | a random 0..99 nonce; it travels in the clear so the lock can derive the key. TLV
//! fields are `A1, A2, …` (`tag | len | bytes`).
//!  - lock/unlock (code 35, apiCommand 6018): A1 u32le(unix), A2 admin id, A3 [0 = lock, 1 = unlock], A4 user name,
//!    A5 the member's short id (hex → bytes). Direction 1 = unlock is the SDK's live-verified open path.
//!  - settings read (code 53, apiCommand 6016): A1, A2. The reply `{cmd:1940, payload:{lock_payload, time:<hex>}}`
//!    decrypts (same key) to a status byte then a flat TLV of every setting: 0xa1 auto-lock on, 0xa2 delay (u16le s),
//!    0xa3 schedule on, 0xa4 / 0xa5 schedule start / end ([hour, minute]).
//!  - auto-lock write (code 52, apiCommand 6015): A1, A2, [0] (setting 0 = auto-lock), [on], u16le(delay), [schedule],
//!    a4 bytes, a5 bytes, [0] — read-modify-write: schedule and its times are passed through from the read. (eufy's
//!    T8506 script writes the current schedule flag where the SDK writes 0; the bytes are the same while it is off.)

use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::api::{AutoLock, Error, LockOutcome, Result};
use crate::backend::{Backend, Core};
use crate::bytes::{hex, tail4, unhex};
use crate::crypto;
use crate::json as j;
use crate::lan_turn::TurnKind;
use crate::p2p::P2PSession;

pub(crate) const TRANSFER_PAYLOAD: i32 = 1940;
const API_ON_OFF_LOCK: u16 = 6018;
const API_GET_SETTINGS: u16 = 6016;
const API_SET_SETTINGS: u16 = 6015;
const CODE_ON_OFF_LOCK: u16 = 35;
const CODE_GET_SETTINGS: u16 = 53;
const CODE_SET_SETTINGS: u16 = 52;
const SENDS: usize = 5;

/// One built `ff09` command: the frame (hex), the key time sent beside it, the sequence number, the api command.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ff09 {
    pub lock_payload: String,
    pub time: u32,
    pub seq_num: u32,
    pub api_command: u16,
}

impl Ff09 {
    /// The TRANSFER_PAYLOAD payload, keys in the app's order.
    pub fn transfer_payload(&self) -> Value {
        j::json!({"apiCommand": self.api_command, "lock_payload": self.lock_payload, "seq_num": self.seq_num, "time": self.time})
    }
}

/// Who is acting: the lock's member record and the name the lock logs.
#[derive(Clone, Debug)]
pub(crate) struct Identity {
    pub admin_user_id: String,
    pub short_user_id: String,
    pub user_name: String,
    pub device_sn: String,
}

fn tlv(fields: &[&[u8]]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        if f.len() > 255 { return Err(Error::Other("ff09: field too long".into())); }
        out.push(0xA1 + i as u8);
        out.push(f.len() as u8);
        out.extend_from_slice(f);
    }
    Ok(out)
}

fn check_identity(admin: &str, sn: &str) -> Result<()> {
    if admin.len() < 12 || !admin.is_ascii() { return Err(Error::Other("ff09: the lock's admin id is missing or too short".into())); }
    if sn.is_empty() || sn.len() > 16 || !sn.is_ascii() { return Err(Error::Other("ff09: the lock's serial doesn't fit the 16-byte IV".into())); }
    Ok(())
}

fn key_iv(admin: &str, sn: &str, key_time: u32) -> ([u8; 16], [u8; 16]) {
    let mut key = [0u8; 16];
    key[..12].copy_from_slice(&admin.as_bytes()[admin.len() - 12..]);
    key[12..].copy_from_slice(&key_time.to_be_bytes());
    let mut iv = [0u8; 16];
    iv[..sn.len()].copy_from_slice(sn.as_bytes());
    (key, iv)
}

fn assemble(code: u16, api_command: u16, plain: &[u8], admin: &str, sn: &str, key_time: u32, seq_num: u32) -> Ff09 {
    let (key, iv) = key_iv(admin, sn, key_time);
    let ct = crypto::aes_cbc_encrypt(&key, &iv, plain, true);
    let mut f = vec![0xFF, 0x09, 0, 0, 3, 0, 2];
    f.extend_from_slice(&(0x4000 | code).to_be_bytes());
    f.extend_from_slice(&ct);
    let size = (f.len() + 1) as u16;
    f[2..4].copy_from_slice(&size.to_le_bytes());
    let x = f.iter().fold(0u8, |a, b| a ^ b);
    f.push(x);
    Ff09 { lock_payload: hex(&f), time: key_time, seq_num, api_command }
}

/// The key time: unix seconds with a 0..99 nonce or-ed into the low bits (as the app makes it).
pub(crate) fn key_time(unix: u32, nonce: u32) -> u32 { unix | nonce }

/// Lock (`engage`) or unlock.
pub(crate) fn build_actuate(engage: bool, id: &Identity, unix: u32, nonce: u32, seq_num: u32) -> Result<Ff09> {
    check_identity(&id.admin_user_id, &id.device_sn)?;
    let short = unhex(&id.short_user_id);
    if id.short_user_id.is_empty() || id.short_user_id.len() % 2 != 0 || short.len() * 2 != id.short_user_id.len() {
        return Err(Error::Other("ff09: the member's short id isn't hex".into()));
    }
    if id.user_name.is_empty() || !id.user_name.is_ascii() { return Err(Error::Other("ff09: no user name".into())); }
    let plain = crypto::zero_pad16(&tlv(&[&unix.to_le_bytes(), id.admin_user_id.as_bytes(), &[if engage { 0 } else { 1 }], id.user_name.as_bytes(), &short])?);
    Ok(assemble(CODE_ON_OFF_LOCK, API_ON_OFF_LOCK, &plain, &id.admin_user_id, &id.device_sn, key_time(unix, nonce), seq_num))
}

/// Read the lock's settings.
pub(crate) fn build_query(id: &Identity, unix: u32, nonce: u32, seq_num: u32) -> Result<Ff09> {
    check_identity(&id.admin_user_id, &id.device_sn)?;
    let plain = crypto::zero_pad16(&tlv(&[&unix.to_le_bytes(), id.admin_user_id.as_bytes()])?);
    Ok(assemble(CODE_GET_SETTINGS, API_GET_SETTINGS, &plain, &id.admin_user_id, &id.device_sn, key_time(unix, nonce), seq_num))
}

/// What an auto-lock write must carry over from the read: the schedule flag and its two times.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Passthrough { pub schedule: u8, pub start: [u8; 2], pub end: [u8; 2] }

/// Write the auto-lock setting.
pub(crate) fn build_autolock(id: &Identity, enabled: bool, delay_seconds: u16, keep: Passthrough, unix: u32, nonce: u32, seq_num: u32) -> Result<Ff09> {
    check_identity(&id.admin_user_id, &id.device_sn)?;
    let plain = crypto::zero_pad16(&tlv(&[
        &unix.to_le_bytes(),
        id.admin_user_id.as_bytes(),
        &[0],
        &[enabled as u8],
        &delay_seconds.to_le_bytes(),
        &[keep.schedule],
        &keep.start,
        &keep.end,
        &[0],
    ])?);
    Ok(assemble(CODE_SET_SETTINGS, API_SET_SETTINGS, &plain, &id.admin_user_id, &id.device_sn, key_time(unix, nonce), seq_num))
}

/// Open a frame from the lock (checks the magic, the size and the xor).
pub(crate) fn decrypt(lock_payload: &str, key_time: u32, admin: &str, sn: &str) -> Result<Vec<u8>> {
    check_identity(admin, sn)?;
    let b = unhex(lock_payload.trim());
    if b.len() < 10 || b[0] != 0xFF || b[1] != 0x09 { return Err(Error::Other("ff09: no ff09 magic".into())); }
    if crate::bytes::u16le(&b, 2) as usize != b.len() { return Err(Error::Other("ff09: size mismatch".into())); }
    if b[..b.len() - 1].iter().fold(0u8, |a, x| a ^ x) != b[b.len() - 1] { return Err(Error::Other("ff09: bad checksum".into())); }
    let (key, iv) = key_iv(admin, sn, key_time);
    crypto::aes_cbc_decrypt(&key, &iv, &b[9..b.len() - 1], true).ok_or_else(|| Error::Other("ff09: the answer doesn't decrypt".into()))
}

/// A decrypted answer: its status byte and the tag → value fields after it.
pub(crate) fn parse_reply(plain: &[u8]) -> Result<(u8, Vec<(u8, Vec<u8>)>)> {
    let status = *plain.first().ok_or_else(|| Error::Other("ff09: empty answer".into()))?;
    let mut fields = Vec::new();
    let mut i = 1;
    while i + 2 <= plain.len() {
        let tag = plain[i];
        if tag == 0 { break; }
        let len = plain[i + 1] as usize;
        if i + 2 + len > plain.len() { break; }
        fields.push((tag, plain[i + 2..i + 2 + len].to_vec()));
        i += 2 + len;
    }
    Ok((status, fields))
}

fn field(fields: &[(u8, Vec<u8>)], tag: u8) -> Option<&[u8]> { fields.iter().find(|(t, _)| *t == tag).map(|(_, v)| v.as_slice()) }

/// The auto-lock part of a settings answer, and what a write must pass through.
pub(crate) fn auto_lock_of(fields: &[(u8, Vec<u8>)]) -> Result<(AutoLock, Passthrough)> {
    let miss = |n: &str| Error::Other(format!("ff09: the settings answer has no {n}"));
    let on = field(fields, 0xA1).and_then(|v| v.first().copied()).ok_or_else(|| miss("auto-lock flag"))?;
    let delay = field(fields, 0xA2).filter(|v| v.len() >= 2).map(|v| u16::from_le_bytes([v[0], v[1]])).ok_or_else(|| miss("delay"))?;
    let schedule = field(fields, 0xA3).and_then(|v| v.first().copied()).ok_or_else(|| miss("schedule flag"))?;
    let two = |t: u8, n: &str| field(fields, t).filter(|v| v.len() >= 2).map(|v| [v[0], v[1]]).ok_or_else(|| miss(n));
    let keep = Passthrough { schedule, start: two(0xA4, "schedule start")?, end: two(0xA5, "schedule end")? };
    Ok((AutoLock { enabled: on != 0, delay_seconds: delay as i32, schedule: schedule != 0 }, keep))
}

/// The key time a reply names (`payload.time`: a hex string live, or a number).
pub(crate) fn reply_time(v: Option<&Value>) -> Option<u32> {
    match v? {
        Value::String(s) => u32::from_str_radix(s.trim(), 16).ok(),
        Value::Number(n) => n.as_u64().map(|x| x as u32),
        _ => None,
    }
}

/// The name the lock logs for us: the member's action name, else its nick name, ASCII only, at most 32 characters.
pub(crate) fn user_name(raw: &Value) -> String {
    let pick = |k: &str| j::s(j::path(raw, &["member", k])).map(|n| n.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').collect::<String>().trim().to_string()).filter(|n| !n.is_empty());
    let mut n = pick("action_user_name").or_else(|| pick("nick_name")).unwrap_or_else(|| "eufyX".into());
    n.truncate(32);
    n
}

// ---- over P2P ------------------------------------------------------------------------------------

fn unix_now() -> u32 { (crate::bytes::now_ms() / 1000) as u32 }
fn nonce() -> u32 { (rand::random::<u32>()) % 100 }

struct LockLink { session: Arc<P2PSession>, channel: u8, clear: bool }

impl Drop for LockLink {
    fn drop(&mut self) { self.session.close("lock action finished"); }
}

async fn identity(core: &Arc<Core>, sn: &str) -> Result<(Identity, u8)> {
    let info = core.info(sn).await?;
    if info.device.kind != crate::api::DeviceKind::Lock { return Err(Error::Other(format!("{} is not a lock", info.device.name))); }
    if info.attached() { return Err(Error::Other("only locks with their own Wi-Fi connection are supported".into())); }
    let admin = info.admin_user_id.clone().ok_or_else(|| Error::Other("the lock's record has no admin id".into()))?;
    let short = j::s(j::path(&info.raw, &["member", "short_user_id"])).filter(|s| !s.is_empty()).unwrap_or_else(|| "0000".into());
    let channel = info.channel.unwrap_or(0).clamp(0, 255) as u8;
    Ok((Identity { admin_user_id: admin, short_user_id: short, user_name: user_name(&info.raw), device_sn: info.device.sn.clone() }, channel))
}

/// Open a short-lived session to the lock and learn how to seal for it.
async fn open(core: &Arc<Core>, sn: &str, channel: u8) -> Result<LockLink> {
    let addr = core.station_addr(sn).await?;
    let session = core.stations.new_session(&addr, &format!("{}/lock", tail4(sn)), TurnKind::Control)?;
    let mut link = LockLink { session: session.clone(), channel, clear: false };
    session.await_connected(None).await?;
    // The gateway answer comes right after connecting: wait for a key, a refusal or an RSA answer.
    let t0 = Instant::now();
    loop {
        if session.has_level2_key() || session.has_ecb_key() { return Ok(link); }
        if session.gateway_refused() {
            link.clear = true;
            return Ok(link);
        }
        if session.has_rsa_gateway() {
            if session.derive_ecb_key().await { return Ok(link); }
            return Err(Error::Other("the lock's session key could not be opened".into()));
        }
        if t0.elapsed() > Duration::from_secs(10) || session.is_closed() {
            return Err(Error::Timeout("the lock offered no session key".into()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Send one ff09 command (five times) and wait for the lock's answer naming its key time; the answer's plaintext.
async fn exchange(core: &Arc<Core>, link: &LockLink, id: &Identity, f: &Ff09, wait: Duration) -> Result<Option<Vec<u8>>> {
    let want = f.time;
    let (_g, rx) = link.session.listen_once(move |fr| {
        let jv = fr.json.as_ref()?;
        if j::i(jv.get("cmd")) != Some(TRANSFER_PAYLOAD) { return None; }
        let p = jv.get("payload")?;
        if reply_time(p.get("time")) != Some(want) { return None; }
        j::s(p.get("lock_payload"))
    });
    let mut sent = false;
    for i in 0..SENDS {
        if link.session.send_set_payload_sealed(TRANSFER_PAYLOAD, link.channel, f.transfer_payload(), 0, link.clear) { sent = true; }
        if i + 1 < SENDS { tokio::time::sleep(Duration::from_millis(200)).await; }
    }
    if !sent { return Err(Error::Other("the command could not be sent to the lock".into())); }
    (core.log)(&format!("[lock {}] api {} sent ({})", tail4(&id.device_sn), f.api_command, if link.clear { "clear" } else if link.session.has_level2_key() { "level-2" } else { "set-payload key" }));
    match tokio::time::timeout(wait, rx).await {
        Ok(Ok(payload)) => decrypt(&payload, want, &id.admin_user_id, &id.device_sn).map(Some),
        _ => Ok(None),
    }
}

async fn read_settings(core: &Arc<Core>, link: &LockLink, id: &Identity) -> Result<(AutoLock, Passthrough)> {
    let unix = unix_now();
    let q = build_query(id, unix, nonce(), unix)?;
    let plain = exchange(core, link, id, &q, Duration::from_secs(10)).await?.ok_or_else(|| Error::Timeout("the lock didn't answer the settings read".into()))?;
    let (status, fields) = parse_reply(&plain)?;
    if status != 0 { return Err(Error::Other(format!("the lock refused the settings read ({status})"))); }
    auto_lock_of(&fields)
}

fn outcome_of(plain: Option<Vec<u8>>) -> LockOutcome {
    match plain.as_deref().map(parse_reply) {
        Some(Ok((0, _))) => LockOutcome::Done,
        Some(Ok((s, _))) => LockOutcome::Refused(s as i32),
        _ => LockOutcome::NoAnswer,
    }
}

impl Backend {
    /// Lock (`lock` true) or unlock a smart lock. Only ever on the user's confirmed request. Read the state again
    /// afterwards (`devices(true)`): the cloud's param 6000 follows within seconds.
    pub async fn lock_door(&self, sn: &str, lock: bool) -> Result<LockOutcome> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move {
            let (id, channel) = identity(&c, &sn).await?;
            let link = open(&c, &sn, channel).await?;
            let unix = unix_now();
            let f = build_actuate(lock, &id, unix, nonce(), unix)?;
            let out = outcome_of(exchange(&c, &link, &id, &f, Duration::from_secs(15)).await?);
            (c.log)(&format!("[lock {}] {}: {:?}", tail4(&sn), if lock { "lock" } else { "unlock" }, out));
            Ok(out)
        }).await
    }

    /// The lock's auto-lock setting, read from the lock itself (opens a P2P session to it; read-only).
    pub async fn auto_lock(&self, sn: &str) -> Result<AutoLock> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move {
            let (id, channel) = identity(&c, &sn).await?;
            let link = open(&c, &sn, channel).await?;
            Ok(read_settings(&c, &link, &id).await?.0)
        }).await
    }

    /// Change the auto-lock setting (read, then write back with only these two changed). Only on the user's
    /// confirmed request.
    pub async fn set_auto_lock(&self, sn: &str, enabled: bool, delay_seconds: i32) -> Result<LockOutcome> {
        let (c, sn) = (self.core.clone(), sn.to_string());
        self.run(async move {
            let delay = u16::try_from(delay_seconds).map_err(|_| Error::Other("auto-lock delay out of range".into()))?;
            let (id, channel) = identity(&c, &sn).await?;
            let link = open(&c, &sn, channel).await?;
            let (_, keep) = read_settings(&c, &link, &id).await?;
            let unix = unix_now();
            let f = build_autolock(&id, enabled, delay, keep, unix, nonce(), unix)?;
            let out = outcome_of(exchange(&c, &link, &id, &f, Duration::from_secs(10)).await?);
            (c.log)(&format!("[lock {}] auto-lock write: {:?}", tail4(&sn), out));
            Ok(out)
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADMIN: &str = "0123456789abcdef0123456789abcdef01234567";
    const SN: &str = "T8506P00000000AB";
    const LOCK: &str = "ff095a00030002402300bdd9aeaf86f7bffcaac7a9a61343a7bd1d07adc05e410a1f1a6540849a843520806632c428030d1586c048e20cc23aaaf95bb482de449b3b0c492ad9568616e0fddc6748ef439e09483dc36f8d04f244";

    fn id() -> Identity { Identity { admin_user_id: ADMIN.into(), short_user_id: "0003".into(), user_name: "tester".into(), device_sn: SN.into() } }

    // Vectors from the SDK's own ff09 functions (dummy identity), see the module docs.
    #[test]
    fn lock_vector() {
        let f = build_actuate(true, &id(), 1_700_000_000, 42, 1_700_000_000).unwrap();
        assert_eq!(f.time, 1_700_000_042);
        assert_eq!(f.seq_num, 1_700_000_000);
        assert_eq!(f.api_command, 6018);
        assert_eq!(f.lock_payload, LOCK);
        assert_eq!(hex(&key_iv(ADMIN, SN, f.time).0), "6364656630313233343536376553f12a");
        let plain = decrypt(&f.lock_payload, f.time, ADMIN, SN).unwrap();
        let want = "a10400f15365a22830313233343536373839616263646566303132333435363738396162636465663031323334353637a30100a406746573746572a502000300";
        assert_eq!(&hex(&plain)[..want.len()], want);
        assert_eq!(plain.len(), 64);
        assert!(plain[want.len() / 2..].iter().all(|&b| b == 0));
    }

    #[test]
    fn unlock_get_set_vectors() {
        let u = build_actuate(false, &id(), 1_700_000_001, 7, 1_700_000_001).unwrap();
        assert_eq!(u.time, 1_700_000_007);
        assert_eq!(u.lock_payload, "ff095a000300024023d601740ee0e87b7ec333786663379ae99d16be8f98be736c05f65760559cf308478071400012d0c999c9127439fdc8e1500aa604661e4217d81c6ea7be766739a0d31cdbcb86540fb580f9c14abda299d9");
        let g = build_query(&id(), 1_700_000_002, 99, 1_700_000_002).unwrap();
        assert_eq!((g.time, g.api_command), (1_700_000_099, 6016));
        assert_eq!(g.lock_payload, "ff094a0003000240355f96326484c87ab5c4362d1724b5b383e8247de926995515935f8ad54b512a4dbce947cd1c3a9537bb14df782f57886be8bf1da94fa41611470e41c4b36ea0da58");
        let keep = Passthrough { schedule: 0, start: 0x0016u16.to_le_bytes(), end: 0x0007u16.to_le_bytes() };
        let s = build_autolock(&id(), true, 90, keep, 1_700_000_003, 5, 1_700_000_003).unwrap();
        assert_eq!((s.time, s.api_command), (1_700_000_007, 6015));
        assert_eq!(s.lock_payload, "ff096a0003000240342e95a4bec0bd86dce82235cc968fe731672eb1572a96c249af39f2d638e5a5c81b50b68596663c7c1a9df202e1ee518850dd4858c903475f5fcbead7367a8171bf189795442fecb7d52c1f43e8aabc4c4811eaabad46cd07f32cf969824e2da38c");
    }

    #[test]
    fn reply_vector() {
        let reply = "ff093a000300024835ebf99c002f4815e00ac89526b52bc3d01ce262974c57621026528d804fc8a2d01b4c6181b908b3a65298dd96171e9516a6";
        let t = reply_time(Some(&Value::String("6553F163".into()))).unwrap();
        assert_eq!(t, 1_700_000_099);
        assert_eq!(reply_time(Some(&j::json!(1_700_000_099u32))), Some(t));
        let plain = decrypt(reply, t, ADMIN, SN).unwrap();
        let (status, fields) = parse_reply(&plain).unwrap();
        assert_eq!(status, 0);
        let (a, keep) = auto_lock_of(&fields).unwrap();
        assert_eq!(a, AutoLock { enabled: true, delay_seconds: 60, schedule: false });
        assert_eq!(keep, Passthrough { schedule: 0, start: [22, 0], end: [7, 0] });
        assert_eq!(outcome_of(Some(plain)), LockOutcome::Done);
        assert_eq!(outcome_of(Some(vec![3])), LockOutcome::Refused(3));
        assert_eq!(outcome_of(None), LockOutcome::NoAnswer);
        // A broken checksum, size or magic is refused.
        let mut bad = reply.to_string();
        bad.replace_range(bad.len() - 2.., "00");
        assert!(decrypt(&bad, t, ADMIN, SN).is_err());
        assert!(decrypt("ff08", t, ADMIN, SN).is_err());
    }

    #[test]
    fn envelopes() {
        let f = build_actuate(true, &id(), 1_700_000_000, 42, 1_700_000_000).unwrap();
        assert_eq!(
            crate::p2p::clear_set_payload_body(TRANSFER_PAYLOAD, f.transfer_payload()),
            format!(r#"{{"cmd":1940,"payload":{{"apiCommand":6018,"lock_payload":"{LOCK}","seq_num":1700000000,"time":1700000042}}}}"#)
        );
    }

    #[test]
    fn identity_rules() {
        let mut bad = id();
        bad.short_user_id = "003".into();
        assert!(build_actuate(true, &bad, 1, 0, 1).is_err());
        let mut bad = id();
        bad.admin_user_id = "short".into();
        assert!(build_query(&bad, 1, 0, 1).is_err());
        assert_eq!(user_name(&j::json!({"member": {"action_user_name": "Ana é", "nick_name": "x"}})), "Ana");
        assert_eq!(user_name(&j::json!({"member": {"nick_name": "nick"}})), "nick");
        assert_eq!(user_name(&j::json!({})), "eufyX");
        assert_eq!(key_time(1_700_000_000, 42), 1_700_000_042);
    }
}
