//! Live view of a HomeBase-attached camera over a dedicated P2P session (Kotlin `LiveStream.kt`, SDK `LiveStream`).
//!
//! Start: 1350/1003 level-2 `{ClientOS, accountId, camera_type:0, entrytype:0, key, streamtype:2}` where `key` is our
//! fresh P-256 public point (X‖Y hex, "IOS"), or, if the station answers with plaintext keyframes, a 1024-bit RSA
//! modulus ("Android") on the next start. It is re-sent every 3 s until video flows, then only after 6 s of silence.
//! Stop: 1350/1004. Frames are delivered to the sink on the session's pump thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::{MediaSink, VideoCodec};
use crate::bytes::now_ms;
use crate::crypto::{self, EcPair, RsaPair};
use crate::json as j;
use crate::media::{self, annexb, audio, video_header as vh, AccessUnit, AccessUnitAssembler, ParamKeeper, VideoFrameDecoder};
use crate::p2p::{ListenerGuard, P2PFrame, P2PSession};
use crate::wire::cmd;
use crate::Log;

#[derive(Clone, Copy, PartialEq)]
enum Opened { Plain, Ecc, Rsa }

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
}

pub(crate) struct LiveStream {
    session: Arc<P2PSession>,
    channel: u8,
    sink: Arc<dyn MediaSink>,
    pub audio: AtomicBool,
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
    pub fn start(session: Arc<P2PSession>, channel: u8, sink: Arc<dyn MediaSink>, audio: bool, log: Log, rt: tokio::runtime::Handle, on_stopped: Box<dyn Fn() + Send + Sync>) -> Arc<LiveStream> {
        let ecc = EcPair::generate();
        let ecc_public_hex = crate::bytes::hex(&ecc.public_uncompressed()[1..65]);
        let now = Instant::now();
        let ls = Arc::new(LiveStream {
            session: session.clone(), channel, sink, audio: AtomicBool::new(audio), log, on_stopped, ecc_public_hex,
            stopped: AtomicBool::new(false), started: now, rt: rt.clone(),
            st: Mutex::new(State {
                decoder: VideoFrameDecoder::new(ecc.secret),
                rsa: None, start_rsa: false, rsa_generating: false, key_answered: false, opened_by: Opened::Plain,
                // Live pieces seen on a HomeBase 3 are whole units up to ~330 KB; accept both known split sizes.
                assembler: AccessUnitAssembler::new(&[media::HB2_CHUNK, media::HB3_CHUNK]),
                awaiting_keyframe: false, params: ParamKeeper::default(), width: 0, height: 0,
                last_media_at: now, flowing: false, last_start_at: now, awaiting_since: now, first_frame_ms: None, first_piece_ms: None,
                video_units: 0, audio_frames: 0, clock_base: None, last_video_ts: 0, max_piece: 0, guards: Vec::new(),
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
        ls.send_start();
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
            }
        }
        if start { self.send_start(); }
        if !self.session.is_connected() { end = Some("P2P session lost".into()); }
        if let Some(e) = end { self.finish(Some(e), true); }
    }

    fn send_start(&self) {
        let (key, os) = {
            let mut st = self.st.lock().unwrap();
            st.last_start_at = Instant::now();
            if !st.start_rsa { (self.ecc_public_hex.clone(), "IOS") }
            else if let Some(r) = &st.rsa { (r.modulus_hex.clone(), "Android") }
            else { return; } // the RSA key is still being made; sent once it's ready
        };
        let payload = j::json!({"ClientOS": os, "accountId": self.session.admin_user_id, "camera_type": 0, "entrytype": 0, "key": key, "streamtype": 2});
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
        }
        if !u.keyframe && st.params.params.is_none() { return None; } // nothing decodable before the first keyframe
        let codec = st.params.codec();
        let (mut w, mut h) = (u.width, u.height);
        if w <= 0 || h <= 0 {
            if let Some((gw, gh)) = st.params.params.as_ref().and_then(|p| p.sps.last()).and_then(|s| annexb::geometry(codec, s)) { w = gw; h = gh; }
        }
        st.width = w;
        st.height = h;
        st.flowing = true;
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
        if self.session.is_connected() { self.session.send_media_payload_level2(cmd::STOP_REALTIME_MEDIA, self.channel, j::json!({})); }
        (self.log)(&format!("[live ch{}] stopped: {units} video, {audio} audio, first frame {:?} ms{}", self.channel, first, error.as_ref().map(|e| format!(", error: {e}")).unwrap_or_default()));
        if notify { self.sink.on_end(error); }
        (self.on_stopped)();
    }

    /// Stop at the app's request (the sink is not told: it asked).
    pub fn stop(&self) { self.finish(None, false); }
}
