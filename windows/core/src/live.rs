//! Live view of a HomeBase-attached camera over a dedicated P2P session (Kotlin `LiveStream.kt`, SDK `LiveStream`).
//!
//! Start: 1350/1003 level-2 `{ClientOS, accountId, camera_type:0, entrytype:0, key, streamtype:2}` where `key` is our
//! fresh P-256 public point (X‖Y hex, "IOS"), or, if the station answers with plaintext keyframes, a 1024-bit RSA
//! modulus ("Android") on the next start. It is re-sent every 3 s until video flows, then only after 6 s of silence.
//! Stop: 1350/1004. Frames are delivered to the sink on the session's pump thread.
//!
//! S4 (T8172) lenses (research/probes-2.md §1): the start carries the lens fields of [`lens_fields`] (one lens, or
//! picture-in-picture). Both lenses have no start fields that work on this firmware, and the camera's last lens
//! choice is sticky, so "both" is the plain start followed, at the first video of that start, by 1350/6202
//! `{camera_id:0, channel_id, msgType:16}` on the same session (both lenses within ~0.35 s; the first ~2 s may be
//! 2688×3040). For 2 s after the 6202 a unit is shown only while the latest keyframe was stacked, the unit that answered
//! the start included: a stacked one (the recording's 2688×3040, or both lenses already) is the first picture at once,
//! the sticky single lens waits for the next stacked keyframe, and a single-lens keyframe after a stacked one holds the
//! picture until the next stacked one, so it doesn't flip from two lenses to one and back. The PTZ lens and
//! picture-in-picture likewise wait (≤ 3 s) past a leading recording keyframe. Frame sizes come from each keyframe's
//! own SPS.
//!
//! A camera that is its own station (no HomeBase: `own_session`) takes the SDK's own-session start instead
//! (`startLiveMedia` / `startLiveJson`, index.js ~18100–18245): outer 1700 `{commandType: 1000, data: {…, encryptkey}}`
//! level-2 sealed (frame type 10), where `encryptkey` is our RSA modulus that each keyframe's media key comes wrapped in;
//! held with a bare 1139 every 3 s once it flows; stopped with the 4-byte channel under 1004. Built from the SDK alone,
//! untested on hardware (no such camera here).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::{Lens, MediaSink, VideoCodec};
use crate::bytes::now_ms;
use crate::crypto::{self, EcPair, RsaPair};
use crate::json as j;
use crate::media::{self, annexb, audio, video_header as vh, AccessUnit, AccessUnitAssembler, ParamKeeper, VideoFrameDecoder};
use crate::p2p::{ListenerGuard, P2PFrame, P2PSession};
use crate::wire::cmd;
use crate::Log;

#[derive(Clone, Copy, PartialEq)]
enum Opened { Plain, Ecc, Rsa }

/// The camera models whose live start takes lens fields (the S4).
pub(crate) fn is_dual_lens_model(model: &str) -> bool { model.starts_with("T8172") }

/// The 1350/1003 start fields that pick an S4 picture (merged over the plain start; measured in probes-2.md §1).
pub(crate) fn lens_fields(lens: Lens) -> serde_json::Map<String, serde_json::Value> {
    let v = match lens {
        Lens::Both => j::json!({}),
        Lens::Wide => j::json!({"camera_type": 0, "stitch_mode": 1, "chn_list": [{"sensor": 0, "cameraType": 0}]}),
        Lens::Ptz => j::json!({"camera_type": 1, "stitch_mode": 1, "chn_list": [{"sensor": 1, "cameraType": 1}]}),
        Lens::PipWide => j::json!({"stitch_mode": 7, "station_video_type": 2, "chn_list": [], "pip_cord": {"x1": 650, "y1": 650, "x2": 1000, "y2": 1000}}),
        Lens::PipPtz => j::json!({"stitch_mode": 7, "station_video_type": 0, "chn_list": []}),
    };
    match v { serde_json::Value::Object(m) => m, _ => unreachable!() }
}

/// The whole start payload (`lens` None: a camera without lenses, today's payload exactly).
pub(crate) fn start_payload(os: &str, account_id: &str, key: &str, lens: Option<Lens>) -> serde_json::Value {
    let mut p = j::json!({"ClientOS": os, "accountId": account_id, "camera_type": 0, "entrytype": 0, "key": key, "streamtype": 2});
    if let (Some(l), serde_json::Value::Object(m)) = (lens, &mut p) { m.extend(lens_fields(l)); }
    p
}

/// The own-session start's frame type (SDK `START_LIVE_FRAME_TYPE_L2`).
const OWN_START_FRAME_TYPE: u8 = 10;
/// SDK `CMD_START_LIVE`: the own-session start's inner command.
const START_LIVE: i32 = 1000;
/// SDK `CMD_STREAM_KEEPALIVE`: holds an own-session stream.
const STREAM_KEEPALIVE: u16 = 1139;

/// The own-session START_LIVE body (SDK `startLiveJson`, every field byte-verified there against the eufy app's own
/// start): `encryptkey` is the RSA modulus the camera wraps each keyframe's media key with.
pub(crate) fn own_session_start(channel: u8, account_id: &str, encrypt_key: &str, now_ms: i64) -> String {
    j::json!({"commandType": START_LIVE, "data": {
        "cmd": START_LIVE, "account_id": account_id, "accountId": account_id, "mValueStrSub": account_id,
        "mChannel": channel, "mValue3": 0, "mValue5": 0, "msg_id": 1, "camera_type": 0, "entrytype": 0,
        "extValue": START_LIVE, "ivalue": 1, "restore": 0, "streamtype": 2, "video_type": 12,
        "timestamp": now_ms, "transaction": now_ms.to_string(), "encryptkey": encrypt_key,
    }}).to_string()
}

/// Both lenses stacked (wide over PTZ): a frame clearly taller than wide.
pub(crate) fn stacked(w: i32, h: i32) -> bool { w > 0 && h as f32 > w as f32 * 0.9 }

/// Showing nothing (or, for both lenses, only what follows a stacked keyframe) until the layout asked for arrives.
#[derive(Clone, Copy)]
struct ShapeGate {
    /// Past this, the next keyframe is shown whatever its layout and the gate is done.
    until: Instant,
    /// Both lenses wanted (a stacked picture); else one live-sized lens.
    stacked: bool,
    /// Both lenses: the latest keyframe was stacked, so the units after it are shown.
    showing: bool,
}

#[derive(Debug, PartialEq)]
enum Gate {
    /// Not shown.
    Hold,
    /// Shown, and the gate stays: both lenses, before the deadline.
    Show,
    /// Shown, and the gate is done: the layout asked for.
    Open,
    /// Shown, and the gate is done: the deadline passed without the layout asked for.
    Late,
}

/// The layout gate on one unit. One lens opens on a live-sized single-picture keyframe (not a 2688×3040 / 3840×2160
/// recording keyframe). Both lenses show a unit while the latest keyframe was stacked, until the deadline: the start's
/// answer can be a stacked recording keyframe with the camera's sticky single lens right behind it, so a single-lens
/// keyframe closes the gate again until the next stacked one. Past the deadline any keyframe opens it.
fn gate_verdict(g: ShapeGate, keyframe: bool, w: i32, h: i32, now: Instant) -> Gate {
    let late = now >= g.until;
    if !keyframe {
        return if !g.showing { Gate::Hold } else if late { Gate::Open } else { Gate::Show };
    }
    let wanted = if g.stacked { stacked(w, h) } else { !stacked(w, h) && w <= 1920 };
    if wanted { if g.stacked && !late { Gate::Show } else { Gate::Open } } else if late { Gate::Late } else { Gate::Hold }
}

/// How long after the 6202 the "both" stream shows only what follows a stacked keyframe before showing whatever comes.
const BOTH_WAIT: Duration = Duration::from_secs(2);
/// How long after a PTZ / picture-in-picture start a recording keyframe is held back.
const ONE_WAIT: Duration = Duration::from_secs(3);

struct State {
    decoder: VideoFrameDecoder,
    rsa: Option<Arc<RsaPair>>,
    start_rsa: bool,
    rsa_generating: bool,
    key_answered: bool,
    opened_by: Opened,
    assembler: AccessUnitAssembler,
    awaiting_keyframe: bool,
    params: ParamKeeper,
    width: i32,
    height: i32,
    last_media_at: Instant,
    flowing: bool,
    last_start_at: Instant,
    awaiting_since: Instant,
    first_frame_ms: Option<u128>,
    first_piece_ms: Option<u128>,
    video_units: u64,
    audio_frames: u64,
    clock_base: Option<(u32, i64)>,
    last_video_ts: i64,
    max_piece: usize,
    guards: Vec<ListenerGuard>,
    /// The size in the latest keyframe's SPS (P-frames inherit it).
    sps_size: Option<(i32, i32)>,
    /// "Both": a start went out and its first video hasn't come yet (then the 6202 is sent).
    want_6202: bool,
    /// Holding back what isn't the layout asked for (see [`gate_verdict`]).
    shape_gate: Option<ShapeGate>,
}

pub(crate) struct LiveStream {
    session: Arc<P2PSession>,
    channel: u8,
    sink: Arc<dyn MediaSink>,
    pub audio: AtomicBool,
    /// S4 only (None: any other camera, today's start).
    lens: Option<Lens>,
    /// The camera is its own station (no HomeBase): the own-session start, keepalive and stop.
    own_session: bool,
    log: Log,
    on_stopped: Box<dyn Fn() + Send + Sync>,
    ecc_public_hex: String,
    stopped: AtomicBool,
    started: Instant,
    st: Mutex<State>,
    rt: tokio::runtime::Handle,
}

/// What a frame produced, handed to the sink after the state lock is released.
enum Out { Video(VideoCodec, bool, i64, u32, u32, Vec<u8>), Audio(i64, Vec<u8>, crate::api::AudioCodec) }

impl LiveStream {
    #[allow(clippy::too_many_arguments)]
    pub fn start(session: Arc<P2PSession>, channel: u8, sink: Arc<dyn MediaSink>, audio: bool, lens: Option<Lens>, own_session: bool, log: Log, rt: tokio::runtime::Handle, on_stopped: Box<dyn Fn() + Send + Sync>) -> Arc<LiveStream> {
        let ecc = EcPair::generate();
        let ecc_public_hex = crate::bytes::hex(&ecc.public_uncompressed()[1..65]);
        let now = Instant::now();
        let ls = Arc::new(LiveStream {
            session: session.clone(), channel, sink, audio: AtomicBool::new(audio), lens, own_session, log, on_stopped, ecc_public_hex,
            stopped: AtomicBool::new(false), started: now, rt: rt.clone(),
            st: Mutex::new(State {
                decoder: VideoFrameDecoder::new(ecc.secret),
                rsa: None, start_rsa: false, rsa_generating: false, key_answered: false, opened_by: Opened::Plain,
                // Live pieces seen on a HomeBase 3 are whole units up to ~330 KB; accept both known split sizes.
                assembler: AccessUnitAssembler::new(&[media::HB2_CHUNK, media::HB3_CHUNK]),
                awaiting_keyframe: false, params: ParamKeeper::default(), width: 0, height: 0,
                last_media_at: now, flowing: false, last_start_at: now, awaiting_since: now, first_frame_ms: None, first_piece_ms: None,
                video_units: 0, audio_frames: 0, clock_base: None, last_video_ts: 0, max_piece: 0, guards: Vec::new(),
                sps_size: None, want_6202: false, shape_gate: None,
            }),
        });
        let w = Arc::downgrade(&ls);
        let g1 = session.add_frame_listener(Arc::new(move |f: &P2PFrame| if let Some(l) = w.upgrade() { l.on_frame(f) }));
        let w = Arc::downgrade(&ls);
        let g2 = session.add_gap_listener(Arc::new(move || if let Some(l) = w.upgrade() { let mut st = l.st.lock().unwrap(); st.assembler.discard(); st.awaiting_keyframe = true; }));
        let w = Arc::downgrade(&ls);
        let g3 = session.add_close_listener(Arc::new(move || if let Some(l) = w.upgrade() {
            let reason = l.session.close_reason().unwrap_or_default();
            l.finish(Some(format!("P2P session ended: {reason}")), true);
        }));
        ls.st.lock().unwrap().guards = vec![g1, g2, g3];
        if own_session {
            // An own-session camera wraps its media keys in the start's RSA modulus (it is never offered a P-256
            // key): make one off this thread, then start.
            { let mut st = ls.st.lock().unwrap(); st.start_rsa = true; st.rsa_generating = true; }
            let me = ls.clone();
            rt.spawn_blocking(move || {
                let r = crypto::generate_rsa1024().map(Arc::new);
                me.st.lock().unwrap().rsa = r;
                if !me.stopped.load(Ordering::Acquire) { me.send_start(); }
            });
        } else {
            ls.send_start();
        }
        let w = Arc::downgrade(&ls);
        rt.spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_secs(1));
            iv.tick().await;
            loop {
                iv.tick().await;
                let Some(l) = w.upgrade() else { return };
                if l.stopped.load(Ordering::Acquire) { return; }
                l.tick();
            }
        });
        ls
    }

    fn tick(&self) {
        let now = Instant::now();
        let mut end = None;
        let mut start = false;
        let mut keepalive = false;
        {
            let mut st = self.st.lock().unwrap();
            if !st.flowing {
                if now.duration_since(st.last_start_at) >= Duration::from_secs(3) { start = true; }
                if now.duration_since(st.awaiting_since) > Duration::from_secs(25) { end = Some("the camera sent no video".to_string()); }
            } else if now.duration_since(st.last_media_at) > Duration::from_secs(6) {
                (self.log)(&format!("[live ch{}] no media for {} ms: re-asserting the stream", self.channel, now.duration_since(st.last_media_at).as_millis()));
                st.flowing = false;
                st.awaiting_since = now;
                start = true;
            } else if self.own_session && now.duration_since(st.last_start_at) >= Duration::from_secs(3) {
                // An own-session stream needs its keepalive (the SDK measured one go quiet at 13.6 s without it).
                st.last_start_at = now;
                keepalive = true;
            }
        }
        if keepalive { self.session.send_command(STREAM_KEEPALIVE, self.channel); }
        if start { self.send_start(); }
        if !self.session.is_connected() { end = Some("P2P session lost".into()); }
        if let Some(e) = end { self.finish(Some(e), true); }
    }

    fn send_start(&self) {
        let (key, os) = {
            let mut st = self.st.lock().unwrap();
            st.last_start_at = Instant::now();
            let ko = if !st.start_rsa { (self.ecc_public_hex.clone(), "IOS") }
            else if let Some(r) = &st.rsa { (r.modulus_hex.clone(), "Android") }
            else { return; }; // the RSA key is still being made; sent once it's ready
            // "Both": each start (a re-assert too) may fall back to the camera's sticky lens: switch again after it.
            if self.lens == Some(Lens::Both) { st.want_6202 = true; }
            // A start can open with a recording keyframe (2688×3040 both lenses, or 3840×2160 wide): for the PTZ lens
            // or a picture-in-picture that's the wrong picture, so wait for the live one (the wide lens is right
            // either way: a stacked frame is cropped to its top).
            if matches!(self.lens, Some(Lens::Ptz | Lens::PipWide | Lens::PipPtz)) {
                st.shape_gate = Some(ShapeGate { until: Instant::now() + ONE_WAIT, stacked: false, showing: false });
            }
            ko
        };
        if self.own_session {
            let body = own_session_start(self.channel, &self.session.admin_user_id, &key, now_ms());
            if !self.session.send_raw_level2(body.as_bytes(), self.channel, cmd::CONTROL_PAYLOAD, 8, OWN_START_FRAME_TYPE) {
                (self.log)(&format!("[live ch{}] own-session start not sent (no level-2 key)", self.channel));
            }
            return;
        }
        let payload = start_payload(os, &self.session.admin_user_id, &key, self.lens);
        if !self.session.send_media_payload_level2(cmd::START_REALTIME_MEDIA, self.channel, payload) {
            (self.log)(&format!("[live ch{}] start not sent (no level-2 key)", self.channel));
        }
    }

    fn on_frame(self: &Arc<Self>, f: &P2PFrame) {
        if self.stopped.load(Ordering::Acquire) { return; }
        if f.command_id != cmd::VIDEO_FRAME && f.command_id != cmd::AUDIO_FRAME { return; }
        if f.channel != self.channel { return; }
        let out = {
            let mut st = self.st.lock().unwrap();
            st.last_media_at = Instant::now();
            if st.first_piece_ms.is_none() {
                let ms = self.started.elapsed().as_millis();
                st.first_piece_ms = Some(ms);
                let r = f.raw();
                (self.log)(&format!("[live ch{}] first media piece after {ms} ms (cmd {}, {} B, key {})", self.channel, f.command_id, r.len(), r.len() > 4 && vh::keyframe(r)));
            }
            if f.command_id == cmd::VIDEO_FRAME { self.on_video(&mut st, f) }
            else if self.audio.load(Ordering::Relaxed) { Self::on_audio(&mut st, f.raw()) } else { None }
        };
        match out {
            Some(Out::Video(c, k, ts, w, h, d)) => self.sink.on_video(c, k, ts, w, h, d),
            Some(Out::Audio(ts, d, c)) => self.sink.on_audio(ts, d, c),
            None => {}
        }
    }

    fn annexb_of(st: &mut State, p: &[u8], sign_code: u8) -> Option<Vec<u8>> {
        if let Some(d) = st.decoder.decode(p) { if media::begins_access_unit(&d) { st.opened_by = Opened::Ecc; } return Some(d); }
        let len = vh::payload_length(p);
        // RSA-wrapped key (own-session style): [hdr 22][RSA(key) 128][?][ECB first 128 bytes][clear tail]
        if let Some(r) = st.rsa.clone() {
            if sign_code > 0 && len >= 128 && p.len() >= 151 {
                if let Some(key) = crypto::rsa_pkcs1_decrypt(&r.key, &p[22..150]).filter(|k| k.len() >= 16) {
                    let k = &key[..if key.len() >= 32 { 32 } else { 16 }];
                    let end = p.len().min(151 + len);
                    if end - 151 >= 128 {
                        let mut out = crypto::aes_ecb(false, k, &p[151..151 + 128]);
                        out.extend_from_slice(&p[151 + 128..end]);
                        st.opened_by = Opened::Rsa;
                        return Some(out);
                    }
                }
            }
        }
        if p.len() > 22 {
            let end = p.len().min(22 + len);
            if end >= 26 && p[22] == 0 && p[23] == 0 && (p[24] == 1 || (p[24] == 0 && p[25] == 1)) {
                st.opened_by = if sign_code > 0 { Opened::Rsa } else { Opened::Plain };
                return Some(p[22..end].to_vec());
            }
        }
        None
    }

    fn on_video(self: &Arc<Self>, st: &mut State, f: &P2PFrame) -> Option<Out> {
        let r = f.raw();
        if r.len() >= 22 {
            let pl = vh::payload_length(r);
            if pl > st.max_piece { st.max_piece = pl; if pl >= 60_000 { (self.log)(&format!("[live ch{}] largest piece so far: {pl} bytes", self.channel)); } }
        }
        let sign = f.sign_code;
        let mut assembler = std::mem::replace(&mut st.assembler, AccessUnitAssembler::new(&[]));
        let (u, dropped) = assembler.push(r, |p| Self::annexb_of(st, p, sign));
        st.assembler = assembler;
        if dropped { st.awaiting_keyframe = true; }
        let u: AccessUnit = u?;
        if st.awaiting_keyframe {
            if !u.keyframe { return None; }
            st.awaiting_keyframe = false;
        }
        let mut data = u.data;
        if u.keyframe {
            data = st.params.keyframe(data); // keyframes must carry their parameter sets
            self.settle_key(st);
            // The size is the keyframe's own SPS (a start can open with one 2688×3040 keyframe before the layout asked for).
            let codec = st.params.codec();
            st.sps_size = st.params.params.as_ref().and_then(|p| p.sps.last()).and_then(|s| annexb::geometry(codec, s));
        }
        if !u.keyframe && st.params.params.is_none() { return None; } // nothing decodable before the first keyframe
        let codec = st.params.codec();
        let (w, h) = st.sps_size.filter(|&(w, h)| w > 0 && h > 0).unwrap_or((u.width, u.height));
        st.flowing = true;
        if st.want_6202 {
            // "Both": the start has been answered; switch this stream to both lenses.
            st.want_6202 = false;
            let ch = self.channel;
            if self.session.send_control_level2(6202, ch, j::json!({"camera_id": 0, "channel_id": ch, "msgType": 16}), 0) {
                (self.log)(&format!("[live ch{ch}] both lenses asked for (6202) after the first frame ({w}x{h}, {} ms)", self.started.elapsed().as_millis()));
                // This unit is the start's answer: the camera's sticky lens, or a stacked keyframe (the recording's
                // 2688×3040 with that lens right behind it, or both lenses already). The gate below shows a stacked
                // one at once; the single lens waits for both lenses, which come with a keyframe ~0.35 s later.
                st.shape_gate = Some(ShapeGate { until: Instant::now() + BOTH_WAIT, stacked: true, showing: false });
            }
        }
        if let Some(g) = st.shape_gate {
            // Show only the layout asked for (as each keyframe says), so the picture doesn't jump from one layout to
            // another and back.
            let what = if g.stacked { "both-lens" } else { "live" };
            match gate_verdict(g, u.keyframe, w, h, Instant::now()) {
                Gate::Hold => {
                    if g.showing {
                        (self.log)(&format!("[live ch{}] a {w}x{h} keyframe after both lenses: held until the next stacked one", self.channel));
                        st.shape_gate = Some(ShapeGate { showing: false, ..g });
                    }
                    return None;
                }
                Gate::Show => if !g.showing {
                    (self.log)(&format!("[live ch{}] {what} picture ({w}x{h}) at {} ms", self.channel, self.started.elapsed().as_millis()));
                    st.shape_gate = Some(ShapeGate { showing: true, ..g });
                },
                Gate::Open => {
                    if !g.showing { (self.log)(&format!("[live ch{}] {what} picture ({w}x{h}) at {} ms", self.channel, self.started.elapsed().as_millis())); }
                    st.shape_gate = None;
                }
                Gate::Late => {
                    (self.log)(&format!("[live ch{}] the layout asked for didn't come in time: showing {w}x{h} as it comes", self.channel));
                    st.shape_gate = None;
                }
            }
        }
        st.width = w;
        st.height = h;
        if st.first_frame_ms.is_none() {
            let ms = self.started.elapsed().as_millis();
            st.first_frame_ms = Some(ms);
            let by = match st.opened_by { Opened::Plain => "plain", Opened::Ecc => "ecc", Opened::Rsa => "rsa" };
            (self.log)(&format!("[live ch{}] first frame after {ms} ms ({codec:?} {w}x{h}, key via {by})", self.channel));
        }
        st.video_units += 1;
        let ts = Self::timestamp_of(st, u.stamp48, u.timestamp32);
        st.last_video_ts = ts;
        Some(Out::Video(codec, u.keyframe, ts, w.max(0) as u32, h.max(0) as u32, data))
    }

    /// Epoch ms: the HomeBase's 6-byte stamp when it is one, else the camera's ms clock anchored to arrival.
    fn timestamp_of(st: &mut State, stamp48: i64, ts32: u32) -> i64 {
        let now = now_ms();
        if (stamp48 - now).abs() < 86_400_000 { return stamp48; }
        let base = *st.clock_base.get_or_insert((ts32, now));
        let d = ts32.wrapping_sub(base.0) as i64;
        if d > 3_600_000 { st.clock_base = Some((ts32, now)); return now; }
        base.1 + d
    }

    fn settle_key(self: &Arc<Self>, st: &mut State) {
        if st.key_answered { return; }
        if st.opened_by == Opened::Plain && !st.start_rsa {
            // A plaintext keyframe answered the P-256 offer: start again with RSA, as the SDK does. The key is made off
            // the pump thread (it takes a moment).
            (self.log)(&format!("[live ch{}] plaintext keyframe answered the P-256 offer: restarting with RSA", self.channel));
            st.start_rsa = true;
            if !st.rsa_generating {
                st.rsa_generating = true;
                let me = self.clone();
                self.rt.spawn_blocking(move || {
                    let r = crypto::generate_rsa1024().map(Arc::new);
                    me.st.lock().unwrap().rsa = r;
                    // The stream may have stopped while the key was made: don't start it again.
                    if me.stopped.load(Ordering::Acquire) { return; }
                    me.send_start();
                });
            }
            return;
        }
        st.key_answered = true;
    }

    fn on_audio(st: &mut State, frame: &[u8]) -> Option<Out> {
        let c = audio::codec_of(frame)?;
        let body = if audio::is_sealed(frame) && st.decoder.media_key.is_some() { st.decoder.open_audio(frame) }
            else if frame.len() > audio::HEADER { Some(frame[audio::HEADER..].to_vec()) } else { None };
        let body = body.filter(|b| !b.is_empty())?;
        st.params.params.as_ref()?;
        st.audio_frames += 1;
        Some(Out::Audio(if st.last_video_ts > 0 { st.last_video_ts } else { now_ms() }, body, c))
    }

    fn finish(&self, error: Option<String>, notify: bool) {
        // From the tick, the pump (session closed) or the app: only the first one ends it.
        if self.stopped.swap(true, Ordering::AcqRel) { return; }
        let (units, audio, first) = {
            let mut st = self.st.lock().unwrap();
            st.guards.clear();
            (st.video_units, st.audio_frames, st.first_frame_ms)
        };
        if self.session.is_connected() {
            if self.own_session { self.session.send_raw_level2(&(self.channel as u32).to_le_bytes(), self.channel, cmd::STOP_REALTIME_MEDIA as u16, 8, 0); }
            else { self.session.send_media_payload_level2(cmd::STOP_REALTIME_MEDIA, self.channel, j::json!({})); }
        }
        (self.log)(&format!("[live ch{}] stopped: {units} video, {audio} audio, first frame {:?} ms{}", self.channel, first, error.as_ref().map(|e| format!(", error: {e}")).unwrap_or_default()));
        if notify { self.sink.on_end(error); }
        (self.on_stopped)();
    }

    /// Stop at the app's request (the sink is not told: it asked).
    pub fn stop(&self) { self.finish(None, false); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_session_start_body() {
        // SDK startLiveJson's level-2 body, field for field and in its order.
        let b = own_session_start(0, "acct", "C0FFEE", 1_700_000_000_123);
        assert_eq!(b, concat!(r#"{"commandType":1000,"data":{"cmd":1000,"account_id":"acct","accountId":"acct","mValueStrSub":"acct","#,
            r#""mChannel":0,"mValue3":0,"mValue5":0,"msg_id":1,"camera_type":0,"entrytype":0,"extValue":1000,"ivalue":1,"restore":0,"#,
            r#""streamtype":2,"video_type":12,"timestamp":1700000000123,"transaction":"1700000000123","encryptkey":"C0FFEE"}}"#));
    }

    #[test]
    fn lens_start_payloads() {
        let plain = start_payload("IOS", "acc", "k", None);
        assert_eq!(plain, j::json!({"ClientOS": "IOS", "accountId": "acc", "camera_type": 0, "entrytype": 0, "key": "k", "streamtype": 2}));
        assert_eq!(start_payload("IOS", "acc", "k", Some(Lens::Both)), plain);
        let w = start_payload("IOS", "acc", "k", Some(Lens::Wide));
        assert_eq!(w["camera_type"], 0);
        assert_eq!(w["stitch_mode"], 1);
        assert_eq!(w["chn_list"], j::json!([{"sensor": 0, "cameraType": 0}]));
        let p = start_payload("IOS", "acc", "k", Some(Lens::Ptz));
        assert_eq!(p["camera_type"], 1);
        assert_eq!(p["chn_list"], j::json!([{"sensor": 1, "cameraType": 1}]));
        let pw = start_payload("IOS", "acc", "k", Some(Lens::PipWide));
        assert_eq!(pw["stitch_mode"], 7);
        assert_eq!(pw["station_video_type"], 2);
        assert_eq!(pw["chn_list"], j::json!([]));
        assert_eq!(pw["pip_cord"], j::json!({"x1": 650, "y1": 650, "x2": 1000, "y2": 1000}));
        let pp = start_payload("IOS", "acc", "k", Some(Lens::PipPtz));
        assert_eq!(pp["station_video_type"], 0);
        assert!(pp.get("pip_cord").is_none());
        assert_eq!(pp["key"], "k");
    }

    #[test]
    fn lens_ids_and_shapes() {
        for l in Lens::ALL { assert_eq!(Lens::from_id(l.id()), l); }
        assert_eq!(Lens::from_id("nonsense"), Lens::Both);
        assert!(stacked(1280, 1440) && stacked(2688, 3040) && stacked(1920, 2160));
        assert!(!stacked(1280, 720) && !stacked(3840, 2160) && !stacked(0, 0));
        assert!(is_dual_lens_model("T8172") && !is_dual_lens_model("T8160"));
    }

    #[test]
    fn layout_gate() {
        let now = Instant::now();
        let both = ShapeGate { until: now + BOTH_WAIT, stacked: true, showing: false };
        assert_eq!(gate_verdict(both, false, 1280, 1440, now), Gate::Hold); // never from a P-frame
        assert_eq!(gate_verdict(both, true, 1280, 720, now), Gate::Hold); // the sticky single lens
        assert_eq!(gate_verdict(both, true, 1280, 1440, now), Gate::Show);
        assert_eq!(gate_verdict(both, true, 2688, 3040, now), Gate::Show); // the start's answer, stacked: shown at once
        assert_eq!(gate_verdict(both, true, 1280, 720, now + BOTH_WAIT), Gate::Late);
        assert_eq!(gate_verdict(both, true, 1280, 1440, now + BOTH_WAIT), Gate::Open);
        // After a stacked keyframe: its P-frames are shown, a single-lens keyframe holds until the next stacked one.
        let showing = ShapeGate { showing: true, ..both };
        assert_eq!(gate_verdict(showing, false, 2688, 3040, now), Gate::Show);
        assert_eq!(gate_verdict(showing, true, 1280, 720, now), Gate::Hold);
        assert_eq!(gate_verdict(showing, true, 1280, 1440, now), Gate::Show);
        assert_eq!(gate_verdict(showing, false, 1280, 1440, now + BOTH_WAIT), Gate::Open);
        let one = ShapeGate { until: now + ONE_WAIT, stacked: false, showing: false };
        assert_eq!(gate_verdict(one, true, 2688, 3040, now), Gate::Hold); // the recording's keyframes
        assert_eq!(gate_verdict(one, true, 3840, 2160, now), Gate::Hold);
        assert_eq!(gate_verdict(one, true, 1280, 720, now), Gate::Open);
        assert_eq!(gate_verdict(one, true, 1920, 1080, now), Gate::Open); // (auto quality)
        assert_eq!(gate_verdict(one, true, 3840, 2160, now + ONE_WAIT), Gate::Late);
    }
}
