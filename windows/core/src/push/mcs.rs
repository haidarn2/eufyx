//! Google's MCS connection (mtalk.google.com:5228, TLS), logged in with a check-in's device id and secret: it carries
//! the pushes (Kotlin `McsClient.kt`, the SDK's `PushClient`). Version 41 + LoginRequest, then framed messages (tag
//! byte + varint length + protobuf), a heartbeat every 5 minutes, reconnection with backoff. Received message ids
//! are reported back at the next login (Google's acknowledgement), so a message isn't delivered twice.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{watch, Notify};

use super::fcm::PushCreds;
use super::proto::{put_varint, ProtoMessage, ProtoWriter};
use crate::Log;

pub(crate) const HOST: &str = "mtalk.google.com";
pub(crate) const PORT: u16 = 5228;
pub(crate) const MCS_VERSION: u8 = 41;
pub(crate) const TAG_HEARTBEAT_PING: u8 = 0;
pub(crate) const TAG_HEARTBEAT_ACK: u8 = 1;
pub(crate) const TAG_LOGIN_REQUEST: u8 = 2;
pub(crate) const TAG_LOGIN_RESPONSE: u8 = 3;
pub(crate) const TAG_CLOSE: u8 = 4;
pub(crate) const TAG_DATA_MESSAGE: u8 = 8;
const MAX_FRAME: usize = 4 * 1024 * 1024;
const MAX_IDS: usize = 200;
const PING_EVERY: Duration = Duration::from_secs(5 * 60);
const DEAD_AFTER: Duration = Duration::from_secs(6 * 60);
const READ_TICK: Duration = Duration::from_secs(60);
/// Login refusals in a row after which the registration is taken as dead (a new one is made).
pub(crate) const MAX_REJECTIONS: u32 = 8;

/// One data message from MCS: its `app_data` pairs, Google's id for it, and when it was sent (ms).
#[derive(Debug, Clone, Default)]
pub(crate) struct McsData {
    pub app_data: Vec<(String, String)>,
    pub persistent_id: Option<String>,
    pub sent_ms: Option<i64>,
}

pub(crate) struct Hooks {
    pub log: Log,
    /// The ids not yet acknowledged changed (persist them: a restart still reports them).
    pub on_ids: Box<dyn Fn(&[String]) + Send + Sync>,
    pub on_connected: Box<dyn Fn(bool) + Send + Sync>,
    pub on_message: Box<dyn Fn(McsData) + Send + Sync>,
}

#[derive(Debug)]
enum End {
    Rejected(String),
    Lost(String),
}

pub(crate) fn encode_frame(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 6);
    v.push(tag);
    put_varint(&mut v, body.len() as u64);
    v.extend_from_slice(body);
    v
}

/// The rest of a frame after its tag: varint length + body.
pub(crate) async fn read_body<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<Vec<u8>> {
    let mut size = 0usize;
    let mut shift = 0;
    loop {
        let b = r.read_u8().await?;
        size |= ((b & 0x7F) as usize) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 28 {
            return Err(std::io::Error::other("bad frame length"));
        }
    }
    if size > MAX_FRAME {
        return Err(std::io::Error::other(format!("frame too large ({size} bytes)")));
    }
    let mut body = vec![0u8; size];
    r.read_exact(&mut body).await?;
    Ok(body)
}

pub(crate) fn login_request(c: &PushCreds, ids: &[String]) -> Vec<u8> {
    let id_hex = c.android_id.parse::<u64>().map(|v| format!("{v:x}")).unwrap_or_default();
    let mut w = ProtoWriter::new();
    w.string(1, "chrome-63.0.3234.0")
        .string(2, "mcs.android.com")
        .string(3, &c.android_id)
        .string(4, &c.android_id)
        .string(5, &c.security_token)
        .string(6, &format!("android-{id_hex}"))
        .message(8, |s| {
            s.string(1, "new_vc").string(2, "1");
        });
    for id in ids {
        w.string(10, id);
    }
    w.bool(12, false)
        .bool(14, true)
        .int(16, 2) // auth service: ANDROID_ID
        .int(17, 1) // network type
        .finish()
}

pub(crate) fn parse_data(body: &[u8]) -> Result<McsData, String> {
    let m = ProtoMessage::parse(body)?;
    let app_data = m.messages(7).into_iter().filter_map(|kv| Some((kv.string(1)?, kv.string(2).unwrap_or_default()))).collect();
    Ok(McsData { app_data, persistent_id: m.string(9), sent_ms: m.num(18).map(|v| v as i64) })
}

/// The login answer: Err(reason) when Google refused it.
pub(crate) fn check_login(body: &[u8]) -> Result<(), String> {
    let m = ProtoMessage::parse(body)?;
    match m.message(3) {
        Some(err) => Err(err.string(2).unwrap_or_else(|| format!("code {}", err.num(1).unwrap_or(0)))),
        None => Ok(()),
    }
}

// (ring, as reqwest uses here: no aws-lc build.)
#[allow(deprecated)]
fn tls() -> tokio_rustls::TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    tokio_rustls::TlsConnector::from(Arc::new(cfg))
}

/// Holds the connection until `stop` turns true; reconnects with backoff. Returns Err when Google keeps refusing
/// the login (the registration is dead: make a new one).
pub(crate) async fn run(creds: PushCreds, ids: Vec<String>, hooks: Hooks, mut stop: watch::Receiver<bool>, reconnect: Arc<Notify>) -> Result<(), String> {
    let ids = Mutex::new(ids);
    let connector = tls();
    let mut backoff = Duration::ZERO;
    let mut rejections = 0u32;
    loop {
        if *stop.borrow() {
            return Ok(());
        }
        let logged_in = AtomicBool::new(false);
        let end = tokio::select! {
            e = session(&connector, &creds, &ids, &hooks, &logged_in) => e,
            _ = stop.changed() => { (hooks.on_connected)(false); return Ok(()) }
            _ = reconnect.notified() => End::Lost("reconnecting (network changed)".into()),
        };
        (hooks.on_connected)(false);
        if logged_in.load(Ordering::Relaxed) {
            backoff = Duration::ZERO;
            rejections = 0;
        }
        match end {
            End::Rejected(m) => {
                rejections += 1;
                // Right after a check-in Google often answers "wrong secret" a few times; it settles.
                (hooks.log)(&format!("[push] MCS login rejected ({m}), try {rejections}"));
                if rejections >= MAX_REJECTIONS {
                    return Err(format!("Google refused the login ({m})"));
                }
            }
            End::Lost(m) => (hooks.log)(&format!("[push] MCS connection lost: {m}")),
        }
        backoff = if backoff.is_zero() {
            Duration::from_secs(5)
        } else if backoff < Duration::from_secs(60) {
            backoff + Duration::from_secs(10)
        } else {
            (backoff + Duration::from_secs(60)).min(Duration::from_secs(600))
        };
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = stop.changed() => return Ok(()),
            _ = reconnect.notified() => backoff = Duration::ZERO,
        }
    }
}

async fn session(connector: &tokio_rustls::TlsConnector, creds: &PushCreds, ids: &Mutex<Vec<String>>, hooks: &Hooks, logged_in: &AtomicBool) -> End {
    let lost = |what: &str, e: &dyn std::fmt::Display| End::Lost(format!("{what}: {e}"));
    let tcp = match tokio::time::timeout(Duration::from_secs(15), tokio::net::TcpStream::connect((HOST, PORT))).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return lost("connect", &e),
        Err(_) => return End::Lost("connect: timed out".into()),
    };
    let _ = tcp.set_nodelay(true);
    let _ = socket2::SockRef::from(&tcp).set_keepalive(true);
    // The host name sets SNI (without it Google presents a self-signed certificate).
    let name = rustls::pki_types::ServerName::try_from(HOST).expect("host name");
    let tls = match tokio::time::timeout(Duration::from_secs(15), connector.connect(name, tcp)).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return lost("TLS", &e),
        Err(_) => return End::Lost("TLS: timed out".into()),
    };
    let (rd, mut wr) = tokio::io::split(tls);
    let mut rd = BufReader::new(rd);
    let sent: Vec<String> = ids.lock().unwrap().clone();
    let mut first = vec![MCS_VERSION];
    first.extend(encode_frame(TAG_LOGIN_REQUEST, &login_request(creds, &sent)));
    if let Err(e) = async { wr.write_all(&first).await?; wr.flush().await }.await {
        return lost("login", &e);
    }
    let version = match tokio::time::timeout(Duration::from_secs(30), rd.read_u8()).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return lost("login", &e),
        Err(_) => return End::Lost("no answer to the login".into()),
    };
    if version < 38 {
        return End::Lost(format!("unexpected MCS version {version}"));
    }
    let mut last_rx = Instant::now();
    let mut last_ping = Instant::now();
    let ping = ProtoWriter::new().finish();
    loop {
        // (read_u8 is cancel-safe: a timeout loses nothing.)
        let tag = match tokio::time::timeout(READ_TICK, rd.read_u8()).await {
            Err(_) => {
                // Idle: our heartbeat every 5 minutes; nothing at all for 6 means the link is dead.
                if last_rx.elapsed() > DEAD_AFTER {
                    return End::Lost("no traffic for 6 minutes".into());
                }
                if last_ping.elapsed() > PING_EVERY {
                    if let Err(e) = send(&mut wr, TAG_HEARTBEAT_PING, &ping).await {
                        return lost("heartbeat", &e);
                    }
                    last_ping = Instant::now();
                }
                continue;
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return End::Lost("closed by Google".into()),
            Ok(Err(e)) => return lost("read", &e),
            Ok(Ok(t)) => t,
        };
        // A link that stalls mid-frame is as dead as a silent one.
        let body = match tokio::time::timeout(READ_TICK, read_body(&mut rd)).await {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return lost("read", &e),
            Err(_) => return End::Lost("stalled mid-frame".into()),
        };
        last_rx = Instant::now();
        if last_ping.elapsed() > PING_EVERY {
            if let Err(e) = send(&mut wr, TAG_HEARTBEAT_PING, &ping).await {
                return lost("heartbeat", &e);
            }
            last_ping = Instant::now();
        }
        match tag {
            TAG_LOGIN_RESPONSE => {
                if let Err(m) = check_login(&body) {
                    return End::Rejected(m);
                }
                // The ids we reported are acknowledged now.
                let now: Vec<String> = {
                    let mut g = ids.lock().unwrap();
                    g.retain(|i| !sent.contains(i));
                    g.clone()
                };
                (hooks.on_ids)(&now);
                logged_in.store(true, Ordering::Relaxed);
                (hooks.on_connected)(true);
                (hooks.log)("[push] connected to Google (MCS)");
            }
            TAG_HEARTBEAT_PING => {
                let m = ProtoMessage::parse(&body).unwrap_or_default();
                let mut w = ProtoWriter::new();
                if let Some(v) = m.num(2) {
                    w.int(2, v as i64);
                }
                if let Err(e) = send(&mut wr, TAG_HEARTBEAT_ACK, &w.finish()).await {
                    return lost("heartbeat", &e);
                }
            }
            TAG_CLOSE => return End::Lost("Google closed the connection".into()),
            // One message we can't read mustn't drop the connection (it would come again on every reconnect).
            TAG_DATA_MESSAGE => match parse_data(&body) {
                Ok(d) => on_data(d, ids, hooks),
                Err(e) => (hooks.log)(&format!("[push] unreadable message skipped: {e}")),
            },
            _ => {} // acks, iq stanzas, presence: nothing to do
        }
    }
}

fn on_data(d: McsData, ids: &Mutex<Vec<String>>, hooks: &Hooks) {
    if let Some(pid) = &d.persistent_id {
        let now = {
            let mut g = ids.lock().unwrap();
            if g.contains(pid) {
                return; // already had it (sent again before our ack)
            }
            g.push(pid.clone());
            // Bounded (they're all sent back at the next login): the oldest are long acknowledged.
            while g.len() > MAX_IDS {
                g.remove(0);
            }
            g.clone()
        };
        (hooks.on_ids)(&now);
    }
    (hooks.on_message)(d);
}

async fn send<W: tokio::io::AsyncWrite + Unpin>(w: &mut W, tag: u8, body: &[u8]) -> std::io::Result<()> {
    w.write_all(&encode_frame(tag, body)).await?;
    w.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds() -> PushCreds {
        PushCreds { fid: "f".into(), android_id: "4096".into(), security_token: "99".into(), fcm_token: "t".into(), created_at: 0 }
    }

    #[test]
    fn frames_round_trip() {
        let body = vec![7u8; 300];
        let f = encode_frame(TAG_DATA_MESSAGE, &body);
        assert_eq!(&f[..3], &[TAG_DATA_MESSAGE, 0xAC, 0x02]);
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let mut r: &[u8] = &f[1..];
            assert_eq!(read_body(&mut r).await.unwrap(), body);
            let mut short: &[u8] = &f[1..100];
            assert!(read_body(&mut short).await.is_err());
            let huge = [0xFF, 0xFF, 0xFF, 0x7F];
            let mut r: &[u8] = &huge;
            assert!(read_body(&mut r).await.is_err());
            let mut empty: &[u8] = &[0];
            assert_eq!(read_body(&mut empty).await.unwrap(), Vec::<u8>::new());
        });
    }

    #[test]
    fn login_carries_ids_and_device() {
        let b = login_request(&creds(), &["0:1".into(), "0:2".into()]);
        let m = ProtoMessage::parse(&b).unwrap();
        assert_eq!(m.string(1).as_deref(), Some("chrome-63.0.3234.0"));
        assert_eq!(m.string(3).as_deref(), Some("4096"));
        assert_eq!(m.string(5).as_deref(), Some("99"));
        assert_eq!(m.string(6).as_deref(), Some("android-1000"));
        assert_eq!(m.num(16), Some(2));
        assert_eq!(m.message(8).and_then(|s| s.string(1)).as_deref(), Some("new_vc"));
    }

    #[test]
    fn data_message() {
        let body = ProtoWriter::new()
            .string(3, "348804314802")
            .message(7, |kv| {
                kv.string(1, "payload").string(2, "abc");
            })
            .message(7, |kv| {
                kv.string(1, "type").string(2, "");
            })
            .string(9, "0:1700000000000%abc")
            .int(18, 1_700_000_000_000)
            .finish();
        let d = parse_data(&body).unwrap();
        assert_eq!(d.app_data, vec![("payload".to_string(), "abc".to_string()), ("type".to_string(), String::new())]);
        assert_eq!(d.persistent_id.as_deref(), Some("0:1700000000000%abc"));
        assert_eq!(d.sent_ms, Some(1_700_000_000_000));
    }

    #[test]
    fn login_answer() {
        assert!(check_login(&ProtoWriter::new().string(1, "x").finish()).is_ok());
        let refused = ProtoWriter::new().message(3, |e| {
            e.int(1, 401).string(2, "wrong secret");
        }).finish();
        assert_eq!(check_login(&refused), Err("wrong secret".into()));
    }

    #[test]
    fn duplicates_and_bounds() {
        let got = Arc::new(Mutex::new(vec![]));
        let g2 = got.clone();
        let hooks = Hooks {
            log: Arc::new(|_| {}),
            on_ids: Box::new(|_| {}),
            on_connected: Box::new(|_| {}),
            on_message: Box::new(move |d| g2.lock().unwrap().push(d)),
        };
        let ids = Mutex::new(vec![]);
        let msg = |p: &str| McsData { persistent_id: Some(p.into()), ..Default::default() };
        on_data(msg("a"), &ids, &hooks);
        on_data(msg("a"), &ids, &hooks);
        assert_eq!(got.lock().unwrap().len(), 1);
        for k in 0..250 {
            on_data(msg(&format!("m{k}")), &ids, &hooks);
        }
        assert_eq!(ids.lock().unwrap().len(), MAX_IDS);
        assert_eq!(ids.lock().unwrap().last().map(String::as_str), Some("m249"));
    }
}
