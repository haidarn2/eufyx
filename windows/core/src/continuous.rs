//! 24/7 (continuous) recording on a HomeBase 3: ranges and paced playback (Kotlin `ContinuousPlayback.kt`, a port of
//! this repo's lib/continuous.mjs).
//!
//! Wire (verified on a T8030 + S4):
//!  - ranges: 1700 wrapper, commandType 6000 `{begin_time, end_time, device_sn, sensor_id:0}` (unix s) → a notify
//!    `{cmd:6000, payload:{videos:[{start_time, stop_time}]}}`.
//!  - play: 1700 / 6001 `{play_type:0, cmd:0, begin_time, device_sn, file_path:"", play_speed, session_id:125, index:0,
//!    sensor_id:0, key:null}`; it starts at the first keyframe at/after begin_time. Media arrives on channel 101: 1300
//!    video (22-byte header, 6-byte epoch-ms stamp @14, clear Annex-B; units above 400 KiB in 409,600-byte pieces),
//!    1301 audio (16-byte header + ADTS).
//!  - verbs (research/probes-2.md §3): `cmd:1` pauses the feed (no frame ~25 ms later); `cmd:2` with the open fields
//!    repeated (`begin_time` unchanged) resumes it from the exact paused place, P-frames first, ~30 ms later; a new
//!    `cmd:0` replaces the feed (a far seek: `cmd:1`, then `cmd:0` at the new time, ~1.3 s to its keyframe). `cmd:5`
//!    (seek) is ignored by this firmware and never sent.
//!  - `play_speed` is the feed rate: 1 ≈ 2× real time with audio; 2–4 every frame, no audio, ~300×; 8+ keyframes only.
//!
//! Frames are queued and released to the sink on the recording's clock × speed (an 8 ms tick on the "pb-tick"
//! thread, which is where this stream's sink callbacks come from), so the sink sees playback in real time like live.
//! When the queue runs far ahead (or the user paused with a few seconds queued) the feed is paused with `cmd:1` and
//! resumed with `cmd:2` when it runs low (a resume that brings nothing in 3 s falls back to a `cmd:0` restart);
//! speed/audio changes refeed (`cmd:0`) from the next keyframe ahead; 45 s / 32 MB of released footage is kept for
//! instant backward seeks, and up to 6 segments left by seeks are cached.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use crate::api::{AudioCodec, Error, MediaSink, Range, StreamHandle, VideoCodec};
use crate::backend::Core;
use crate::bytes::{now_ms, tail4, ule_n};
use crate::json as j;
use crate::media::{self, annexb, AccessUnitAssembler};
use crate::p2p::{ListenerGuard, P2PFrame, P2PSession};
use crate::wire::cmd;
use crate::Log;

pub(crate) const PLAYBACK_CHANNEL: u8 = 101;
pub(crate) const SPEEDS: [i32; 5] = [1, 2, 4, 8, 16];
const CMD_SYNC: i32 = 6000;
const CMD_PLAY: i32 = 6001;
const NO_FOOTAGE_MS: i64 = 12_000;
/// No answer this long after asking: give up on this connection (the player reopens on a fresh one). The HomeBase
/// takes 0.6–4.6 s to start older footage (7.3 and 10.6 s seen once each), so not sooner.
const REASK_MS: i64 = 8_000;
/// Most footage queued ahead of the playhead, whatever the speed.
const QUEUE_MAX_BYTES: usize = 48 * 1024 * 1024;
/// The error a stuck feed ends with (the player reopens it on a fresh connection).
pub const STUCK: &str = "the HomeBase stopped answering";
/// At most one play this often (three in as many seconds wedged the HomeBase's 24/7 playback on that connection).
const MIN_FEED_GAP_MS: i64 = 1_500;
/// Between a stop and the next play.
const STOP_GAP_MS: i64 = 300;
/// A seek's answer starts at the keyframe at or just after the time asked for: within this.
const NEAR_MS: i64 = 120_000;
const IDLE_END_MS: i64 = 15_000;
const HISTORY_MS: i64 = 45_000;
const HISTORY_BYTES: usize = 32 * 1024 * 1024;
const PRE_ROLL_S: i64 = 2;
const CACHE_SEGMENTS: usize = 6;
const CACHE_BYTES: usize = 24 * 1024 * 1024;
const SEGMENT_BYTES: usize = 16 * 1024 * 1024;
/// A resumed feed (`cmd:2`) that brings no video this long falls back to a restart (`cmd:0`).
const RESUME_WATCH_MS: i64 = 3_000;
/// The user paused: once this much is queued ahead, the feed pauses too.
const USER_PAUSE_AHEAD_MS: i64 = 3_000;

fn control(session: &P2PSession, channel: u8, command_type: i32, data: Value) -> Result<(), Error> {
    let json = j::json!({"commandType": command_type, "data": data}).to_string();
    if session.send_raw_level2(json.as_bytes(), channel, cmd::CONTROL_PAYLOAD, 8, 0) { Ok(()) } else { Err(Error::Other("HomeBase not connected (or no level-2 key)".into())) }
}

fn range_locks() -> &'static Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
    static L: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// stationSn → the playback running there (the station serves one at a time).
fn active() -> &'static Mutex<HashMap<String, Weak<Player>>> {
    static A: OnceLock<Mutex<HashMap<String, Weak<Player>>>> = OnceLock::new();
    A.get_or_init(Default::default)
}

/// Range answers aren't tagged by camera or query: one query at a time per HomeBase; once asked, the exchange runs to
/// its answer (or timeout) even if the caller goes away, so its late answer can't be taken as the next query's.
pub(crate) async fn ranges(core: &Arc<Core>, sn: &str, from_sec: i64, to_sec: i64) -> Result<Vec<Range>, Error> {
    let station = core.info(sn).await?.station_sn;
    let lock = range_locks().lock().unwrap().entry(station).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))).clone();
    let (core, sn) = (core.clone(), sn.to_string());
    core.rt.clone().spawn(async move {
        let _g = lock.lock().await;
        let channel = core.camera_channel(&sn).await?;
        let session = core.control_session(&sn).await?;
        let (_lg, rx) = session.listen_once(move |f| {
            let p = f.j("payload")?;
            if j::i(f.j("cmd")) != Some(CMD_SYNC) || !p.is_object() { return None; }
            if p.get("begin_time").is_some() && j::l(p.get("begin_time")) != Some(from_sec) { return None; }
            Some(j::arr(p.get("videos")).map(|v| v.iter().filter_map(|x| {
                let (s, e) = (j::l(x.get("start_time"))?, j::l(x.get("stop_time"))?);
                (e > s).then_some(Range { start_sec: s, end_sec: e })
            }).collect()).unwrap_or_default())
        });
        control(&session, channel, CMD_SYNC, j::json!({"begin_time": from_sec, "end_time": to_sec, "device_sn": sn, "sensor_id": 0}))?;
        match tokio::time::timeout(Duration::from_secs(10), rx).await {
            Ok(Ok(r)) => Ok(r),
            _ => Err(Error::Timeout("the HomeBase didn't answer the 24/7 range query".into())),
        }
    }).await.map_err(|e| Error::Other(format!("range query: {e}")))?
}

/// The handle the app holds; calls made before the player exists are replayed onto it.
pub(crate) struct Handle {
    inner: Mutex<HandleState>,
}

#[derive(Default)]
struct HandleState { player: Option<Arc<Player>>, closed: bool, pending: Vec<Box<dyn FnOnce(&Arc<Player>) + Send>> }

impl Handle {
    fn run(&self, op: impl FnOnce(&Arc<Player>) + Send + 'static) {
        let mut h = self.inner.lock().unwrap();
        match h.player.clone() { Some(p) => { drop(h); op(&p) } None => h.pending.push(Box::new(op)) }
    }
}

impl StreamHandle for Handle {
    fn seek(&self, t: i64, hold: bool) { self.run(move |p| p.seek(t, hold)); }
    fn set_speed(&self, s: i32) { self.run(move |p| p.set_speed(s)); }
    fn set_audio(&self, on: bool) { self.run(move |p| p.set_audio(on)); }
    fn pause(&self) { self.run(|p| p.pause()); }
    fn resume(&self) { self.run(|p| p.resume()); }
    fn close(&self) {
        let p = { let mut h = self.inner.lock().unwrap(); h.closed = true; h.pending.clear(); h.player.take() };
        if let Some(p) = p { p.stop(None, false); }
    }
}
impl Drop for Handle { fn drop(&mut self) { self.close(); } }

pub(crate) fn open(core: &Arc<Core>, sn: &str, begin_sec: i64, sink: Arc<dyn MediaSink>, speed: i32, audio: bool) -> Box<dyn StreamHandle> {
    let h = Arc::new(Handle { inner: Mutex::new(HandleState::default()) });
    let (core2, sn2, h2) = (core.clone(), sn.to_string(), h.clone());
    core.rt.spawn(async move {
        let r = async {
            let info = core2.info(&sn2).await?;
            let channel = core2.camera_channel(&sn2).await?;
            let session = core2.control_session(&sn2).await?;
            let mut hs = h2.inner.lock().unwrap();
            if hs.closed { return Ok(()); }
            let p = Player::new(session, info.station_sn.clone(), sn2.clone(), channel, sink.clone(), if SPEEDS.contains(&speed) { speed } else { 1 }, audio, core2.log.clone());
            p.start(begin_sec * 1000);
            for op in hs.pending.drain(..) { op(&p); }
            hs.player = Some(p);
            Ok::<(), Error>(())
        }.await;
        if let Err(e) = r { if !h2.inner.lock().unwrap().closed { sink.on_end(Some(e.to_string())); } }
    });
    Box::new(ArcHandle(h))
}

/// The boxed handle (the inner one is shared with the opening task).
struct ArcHandle(Arc<Handle>);
impl StreamHandle for ArcHandle {
    fn seek(&self, t: i64, hold: bool) { self.0.seek(t, hold) }
    fn set_speed(&self, s: i32) { self.0.set_speed(s) }
    fn set_audio(&self, on: bool) { self.0.set_audio(on) }
    fn pause(&self) { self.0.pause() }
    fn resume(&self) { self.0.resume() }
    fn close(&self) { self.0.close() }
}
impl Drop for ArcHandle { fn drop(&mut self) { self.0.close(); } }

#[derive(Clone)]
struct Item { ts: i64, video: bool, key: bool, data: Arc<Vec<u8>>, codec: VideoCodec, width: i32, height: i32 }

#[derive(Clone, Copy)]
struct Gate { from: i64, at: i64, seek: bool }

/// Whether a seek to `t` is answered by the seek play starting at `from`: its first keyframe is at or after `from`, and
/// a seek's own play would start `PRE_ROLL_S` before `t`, so anything from there to `t` is the same place.
fn feed_goes_to(from: i64, t: i64) -> bool { t >= from && t - from <= PRE_ROLL_S * 1000 }

struct Segment { items: Vec<Item>, bytes: usize }

struct St {
    speed: i32,
    want_audio: bool,
    user_paused: bool,
    paused: bool,
    step_one: bool,
    queue: Vec<Item>,
    history: Vec<Item>,
    history_bytes: usize,
    segments: Vec<Segment>,
    anchor_wall: i64,
    anchor_ts: i64,
    anchored: bool,
    last_released: Option<i64>,
    last_queued_ts: i64,
    last_video_ts: Option<i64>,
    drop_audio: bool,
    configured: bool,
    last_codec: VideoCodec,
    /// The feed rate of the feed asked for (running or paused); 0: none.
    feed: i32,
    /// The feed is paused (`cmd:1`): resumed with `cmd:2`.
    feed_paused: bool,
    /// When the last `cmd:2` went out, until its first video (the watchdog).
    resume_sent_at: Option<i64>,
    /// No feed: restart it (`cmd:0`) at this keyframe time when the queue runs low (after a seek into cached footage).
    restart_at: Option<i64>,
    gate: Option<Gate>,
    last_frame_at: i64,
    awaiting_since: i64,
    last_feed_at: i64,
    deferred_feed: Option<i64>,
    reasked: bool,
    /// The feed last asked for has answered: video near `feed_from` has come (for the re-ask).
    got_any: bool,
    /// Where the feed last asked for starts (epoch ms).
    feed_from: i64,
    need_key: bool,
    play_args: Option<Value>,
    last_stop_at: i64,
    play_due_at: i64,
    refeed_pending: bool,
    stat_video: u64,
    stat_audio: u64,
    stat_feeds: u64,
    first_ms: Option<i64>,
    assembler: AccessUnitAssembler,
    trace_any: bool,
    trace_video: bool,
    trace_rejected: u32,
}

pub(crate) struct Player {
    me: Weak<Player>,
    session: Arc<P2PSession>,
    station_sn: String,
    sn: String,
    channel: u8,
    sink: Arc<dyn MediaSink>,
    log: Log,
    tag: String,
    t0: i64,
    trace: bool,
    stopped: AtomicBool,
    st: Mutex<St>,
    /// Serialises emitting released frames with a seek's flush (taken before `st`, never inside it).
    emit: Mutex<()>,
    guards: Mutex<Vec<ListenerGuard>>,
}

impl St {
    fn feed_for(&self) -> i32 { if self.speed >= 16 { 8 } else if self.speed == 1 && self.want_audio { 1 } else { 2 } }
    fn gap_ms(&self) -> i64 { if self.feed >= 8 || self.speed >= 16 { 30_000 } else { 3_000 } }
    fn ahead(&self) -> i64 { match (self.queue.first(), self.queue.last()) { (Some(f), Some(l)) => l.ts - self.last_released.unwrap_or(f.ts), _ => 0 } }
    fn low_ms(&self) -> i64 { 15_000i64.max(4_000 * self.speed as i64) }
    fn high_ms(&self) -> i64 { self.low_ms() + (30_000.0 * (self.speed as f64 / 2.0).max(1.0)) as i64 }
    fn last_queued_video_ts(&self) -> i64 { self.queue.iter().rev().find(|i| i.video).map(|i| i.ts).or(self.last_released).unwrap_or(i64::MIN) }
    fn queue_bytes(&self) -> usize { self.queue.iter().map(|i| i.data.len()).sum() }

    fn cut_at_last_key(&mut self) -> Option<i64> {
        let k = self.queue.iter().rposition(|i| i.key)?;
        let ts = self.queue[k].ts;
        self.queue.truncate(k);
        self.last_queued_ts = self.last_queued_video_ts();
        Some(ts)
    }

    fn remember(&mut self, it: Item) {
        self.history_bytes += it.data.len();
        let ts = it.ts;
        self.history.push(it);
        let mut drop_n = 0;
        while drop_n < self.history.len() && (self.history[drop_n].ts < ts - HISTORY_MS || self.history_bytes > HISTORY_BYTES) {
            self.history_bytes -= self.history[drop_n].data.len();
            drop_n += 1;
        }
        if drop_n > 0 { self.history.drain(..drop_n); }
    }

    /// Whether a released item goes to the sink.
    fn should_emit(&mut self, it: &Item) -> bool {
        if it.video {
            if it.key { self.configured = true; } else if !self.configured { return false; }
            return true;
        }
        self.speed == 1 // no audio off 1×
    }

    /// Remember footage a seek is leaving (from its first keyframe, at most SEGMENT_BYTES).
    fn keep(&mut self, all: &[Item]) {
        let Some(mut from) = all.iter().position(|i| i.video && i.key) else { return };
        let mut bytes: usize = all[from..].iter().map(|i| i.data.len()).sum();
        while bytes > SEGMENT_BYTES {
            let Some(next) = (from + 1..all.len()).find(|&i| all[i].video && all[i].key) else { return };
            bytes -= all[from..next].iter().map(|i| i.data.len()).sum::<usize>();
            from = next;
        }
        let items = all[from..].to_vec();
        if items.last().unwrap().ts - items[0].ts < 3_000 { return; }
        let (first, last) = (items[0].ts, items.last().unwrap().ts);
        self.segments.retain(|s| !(s.items[0].ts <= last && s.items.last().unwrap().ts >= first));
        self.segments.push(Segment { items, bytes });
        while self.segments.len() > CACHE_SEGMENTS || self.segments.iter().map(|s| s.bytes).sum::<usize>() > CACHE_BYTES { self.segments.remove(0); }
    }

    /// A kept segment with a keyframe at most 6 s before `t`, footage at least 3 s past it, and a later keyframe.
    fn cached_at(&self, t: i64) -> Option<(usize, usize)> {
        for (si, seg) in self.segments.iter().enumerate().rev() {
            if seg.items.last().unwrap().ts < t + 3_000 || seg.items[0].ts > t { continue; }
            if let Some(k) = seg.items.iter().rposition(|i| i.key && i.ts <= t) {
                if seg.items[k].ts >= t - 6_000 && seg.items[k + 1..].iter().any(|i| i.key) { return Some((si, k)); }
            }
        }
        None
    }
}

impl Player {
    #[allow(clippy::too_many_arguments)]
    fn new(session: Arc<P2PSession>, station_sn: String, sn: String, channel: u8, sink: Arc<dyn MediaSink>, speed: i32, audio: bool, log: Log) -> Arc<Player> {
        let t0 = now_ms();
        Arc::new_cyclic(|me| Player {
            me: me.clone(), tag: format!("[24/7 {}]", tail4(&sn)), session, station_sn, sn, channel, sink, log, t0,
            trace: std::env::var_os("EUFY_TRACE").is_some(), stopped: AtomicBool::new(false), emit: Mutex::new(()), guards: Mutex::new(Vec::new()),
            st: Mutex::new(St {
                speed, want_audio: audio, user_paused: false, paused: false, step_one: false, queue: Vec::new(), history: Vec::new(),
                history_bytes: 0, segments: Vec::new(), anchor_wall: 0, anchor_ts: 0, anchored: false, last_released: None,
                last_queued_ts: i64::MIN, last_video_ts: None, drop_audio: false, configured: false, last_codec: VideoCodec::H264,
                feed: 0, feed_paused: false, resume_sent_at: None, restart_at: None, gate: None, last_frame_at: 0, awaiting_since: t0, last_feed_at: 0, deferred_feed: None,
                reasked: false, got_any: false, feed_from: 0, need_key: false, play_args: None, last_stop_at: 0, play_due_at: 0, refeed_pending: false,
                stat_video: 0, stat_audio: 0, stat_feeds: 0, first_ms: None, assembler: AccessUnitAssembler::new(&[media::HB3_CHUNK]),
                trace_any: false, trace_video: false, trace_rejected: 0,
            }),
        })
    }

    fn start(self: &Arc<Self>, from_ms: i64) {
        let prev = active().lock().unwrap().insert(self.station_sn.clone(), Arc::downgrade(self));
        if let Some(p) = prev.and_then(|w| w.upgrade()) { if !Arc::ptr_eq(&p, self) { p.stop(Some("another 24/7 playback started on this HomeBase".into()), true); } }
        let (w1, w2, w3) = (self.me.clone(), self.me.clone(), self.me.clone());
        let guards = vec![
            self.session.add_frame_listener(Arc::new(move |f: &P2PFrame| if let Some(p) = w1.upgrade() { p.on_data(f) })),
            self.session.add_close_listener(Arc::new(move || if let Some(p) = w2.upgrade() { p.stop(Some("P2P session lost".into()), true) })),
            self.session.add_gap_listener(Arc::new(move || if let Some(p) = w3.upgrade() { let mut st = p.st.lock().unwrap(); st.assembler.discard(); st.need_key = true; })),
        ];
        *self.guards.lock().unwrap() = guards;
        { let mut st = self.st.lock().unwrap(); self.start_feed(&mut st, from_ms, true); }
        let w = self.me.clone();
        let _ = std::thread::Builder::new().name("pb-tick".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_millis(8));
            let Some(p) = w.upgrade() else { return };
            if p.stopped.load(Ordering::Acquire) { return; }
            p.on_tick();
        });
    }

    /// `cmd:1` (pause; the short form), stamped for the gap before the next play.
    fn send_pause(&self, st: &mut St) {
        st.last_stop_at = now_ms();
        let _ = control(&self.session, self.channel, CMD_PLAY, j::json!({"cmd": 1, "play_type": 0, "device_sn": self.sn, "play_speed": 1, "session_id": 125, "sensor_id": 0}));
    }

    /// Stop the HomeBase's feed (if one runs); true when a stop went out. A paused feed needs none: the next `cmd:0`
    /// replaces it.
    fn halt(&self, st: &mut St) -> bool {
        if st.feed == 0 { return false; }
        st.feed = 0;
        st.resume_sent_at = None;
        if std::mem::take(&mut st.feed_paused) { return false; }
        self.send_pause(st);
        true
    }

    /// Pause the running feed (`cmd:1`), keeping everything queued: it resumes from here with `cmd:2`.
    fn pause_feed(&self, st: &mut St, why: &str) {
        if st.feed == 0 || st.feed_paused { return; }
        st.feed_paused = true;
        st.resume_sent_at = None;
        self.send_pause(st);
        { (self.log)(&format!("{} feed paused ({why}, {} ms ahead)", self.tag, st.ahead())); }
    }

    /// Resume a paused feed: `cmd:2` with the open fields repeated. Its frames continue the queue (P-frames first).
    fn resume_feed(&self, st: &mut St) {
        let Some(mut a) = st.play_args.clone() else { return };
        a["cmd"] = j::json!(2);
        st.feed_paused = false;
        let now = now_ms();
        st.resume_sent_at = Some(now);
        st.last_frame_at = now; // (the idle-end clock: the pause wasn't idleness)
        let _ = control(&self.session, self.channel, CMD_PLAY, a);
        { (self.log)(&format!("{} feed resumed ({} ms ahead)", self.tag, st.ahead())); }
    }

    fn send_play(&self, st: &mut St) {
        st.play_due_at = 0;
        st.last_feed_at = now_ms();
        if let Some(a) = st.play_args.clone() { let _ = control(&self.session, self.channel, CMD_PLAY, a); }
    }

    fn start_feed(&self, st: &mut St, from_ts: i64, seek: bool) {
        let now = now_ms();
        // A search still under way is simply replaced: the pause and the new play cancel it. (Measured 2026-12-08:
        // sent 0.3–3 s into a slow search on the same connection, the new place played 0.5–1.9 s later, 8 of 8; a play
        // on a fresh connection right after giving a search up never answered, 0 of 3.) Never more than one play every
        // MIN_FEED_GAP_MS, though, the latest place winning: three in as many seconds wedged it. (Whether or not the
        // play before has landed: a quick one lands in half a second.)
        if seek && st.feed != 0 && now - st.last_feed_at < MIN_FEED_GAP_MS {
            st.deferred_feed = Some(from_ts);
            st.gate = Some(Gate { from: from_ts, at: now, seek: true });
            st.awaiting_since = now;
            return;
        }
        st.deferred_feed = None;
        st.last_feed_at = now;
        st.reasked = false;
        let stopped = self.halt(st);
        st.restart_at = None;
        st.feed = st.feed_for();
        st.stat_feeds += 1;
        st.gate = Some(Gate { from: from_ts, at: now_ms(), seek });
        st.trace_any = false; st.trace_video = false; st.trace_rejected = 0;
        st.got_any = false;
        st.feed_from = from_ts;
        st.need_key = false;
        st.awaiting_since = now_ms();
        st.last_frame_at = st.awaiting_since;
        st.assembler = AccessUnitAssembler::new(&[media::HB3_CHUNK]);
        st.play_args = Some(j::json!({
            "play_type": 0, "cmd": 0, "begin_time": from_ts.div_euclid(1000) - if seek { 0 } else { PRE_ROLL_S },
            "device_sn": self.sn, "file_path": "", "play_speed": st.feed, "session_id": 125, "index": 0, "sensor_id": 0, "key": Value::Null,
        }));
        // Right after a stop the HomeBase needs a moment before the next play (back to back, it can miss it).
        if stopped || now - st.last_stop_at < STOP_GAP_MS { st.play_due_at = now.max(st.last_stop_at) + STOP_GAP_MS; } else { self.send_play(st); }
    }

    fn refeed(&self, st: &mut St) {
        if st.gate.is_some() || (st.feed_for() == st.feed && st.restart_at.is_none()) { return; }
        let lead = st.last_released.map(|r| r + if st.feed_for() == 1 { 1500 } else { 300 }).unwrap_or(0);
        let resume = if let Some(k) = st.queue.iter().position(|i| i.key && i.ts >= lead) {
            let ts = st.queue[k].ts;
            st.queue.truncate(k);
            st.last_queued_ts = st.last_queued_video_ts();
            ts
        } else if let Some(h) = st.restart_at { h } else if st.last_queued_ts > i64::MIN { st.last_queued_ts + 1 } else { return };
        self.start_feed(st, resume, false);
    }

    fn throttle(&self, st: &mut St) {
        if let Some(h) = st.restart_at {
            if st.ahead() < st.low_ms() { self.start_feed(st, h, false); }
            return;
        }
        if st.feed == 0 { return; }
        if st.feed_paused {
            // Running low again: carry on from exactly where the feed paused (not while the user holds a pause).
            if !st.user_paused && st.ahead() < st.low_ms() && now_ms() - st.last_stop_at >= STOP_GAP_MS { self.resume_feed(st); }
            return;
        }
        // Only a feed that is answering (no seek waiting for its keyframe, no play still to go out) is paused.
        if st.gate.is_some() || st.deferred_feed.is_some() || st.play_due_at != 0 { return; }
        // Far ahead in time, or (fast speeds of 4K footage) in memory; or the user paused with a few seconds queued.
        if st.ahead() > st.high_ms() || (st.ahead() > st.low_ms() && st.queue_bytes() > QUEUE_MAX_BYTES) { self.pause_feed(st, "far ahead"); }
        else if st.user_paused && st.ahead() >= USER_PAUSE_AHEAD_MS { self.pause_feed(st, "user paused"); }
    }

    fn on_data(&self, f: &P2PFrame) {
        if f.channel != PLAYBACK_CHANNEL || self.stopped.load(Ordering::Acquire) { return; }
        let raw = f.raw();
        let mut st = self.st.lock().unwrap();
        if self.trace {
            if let Some(g) = st.gate {
                let dt = now_ms() - g.at;
                if !st.trace_any { st.trace_any = true; (self.log)(&format!("{} trace: first datagram +{dt} ms (cmd {}, {} B)", self.tag, f.command_id, raw.len())); }
                if f.command_id == cmd::VIDEO_FRAME && raw.len() >= 22 && !st.trace_video {
                    st.trace_video = true;
                    (self.log)(&format!("{} trace: first video piece +{dt} ms, ts {} ms vs request", self.tag, ule_n(raw, 14, 6) - g.from));
                }
            }
        }
        // An answer to the feed asked for: video near where it starts (footage still in flight from the feed it
        // replaced must not count; a seek waiting its turn doesn't move it).
        if !st.got_any && f.command_id == cmd::VIDEO_FRAME && raw.len() >= 22 {
            let vts = ule_n(raw, 14, 6);
            if vts >= st.feed_from - 10_000 && vts <= st.feed_from + NEAR_MS { st.got_any = true; }
        }
        if f.command_id != cmd::VIDEO_FRAME && f.command_id != cmd::AUDIO_FRAME { return; }
        if st.restart_at.is_some() || st.feed == 0 || st.deferred_feed.is_some() { return; }
        if f.command_id == cmd::VIDEO_FRAME {
            if raw.len() < 22 { return; }
            let ts = ule_n(raw, 14, 6);
            let (u, _) = st.assembler.push(raw, media::clear_body);
            if let Some(u) = u {
                let mut accept = true;
                if let Some(g) = st.gate {
                    let since = now_ms() - g.at;
                    if !u.keyframe || ts < g.from {
                        accept = false;
                        if self.trace && st.trace_rejected < 3 { st.trace_rejected += 1; (self.log)(&format!("{} trace: rejected +{since} ms key={} ts {} ms vs request, {} B", self.tag, u.keyframe, ts - g.from, u.data.len())); }
                    } else if g.seek && ts > g.from + 15_000 && since < 600 { accept = false; }
                    // Far past the time asked for: footage still coming from an earlier request, never the answer.
                    else if ts > g.from + NEAR_MS { accept = false; }
                    else {
                        if g.seek { (self.log)(&format!("{} seek landed: {since} ms, first keyframe {} s after the time asked for", self.tag, (ts - g.from) / 1000)); }
                        st.gate = None;
                        if st.first_ms.is_none() { st.first_ms = Some(now_ms() - self.t0); }
                        if st.feed_for() != st.feed { st.refeed_pending = true; }
                    }
                }
                if accept && st.need_key {
                    // After lost datagrams the frames until the next keyframe can't be decoded properly.
                    if u.keyframe { st.need_key = false; } else { accept = false; }
                }
                if accept {
                    if ts <= st.last_queued_ts { st.drop_audio = true; } // a duplicate from an old feed
                    else {
                        if let Some(at) = st.resume_sent_at.take() {
                            (self.log)(&format!("{} resumed: first frame {} ms after cmd:2 (key {})", self.tag, now_ms() - at, u.keyframe));
                        }
                        st.drop_audio = false;
                        st.last_frame_at = now_ms();
                        st.last_queued_ts = ts;
                        st.last_video_ts = Some(ts);
                        st.stat_video += 1;
                        let codec = if u.keyframe { let c = annexb::sniff_codec(&u.data).unwrap_or(st.last_codec); st.last_codec = c; c } else { st.last_codec };
                        st.queue.push(Item { ts, video: true, key: u.keyframe, data: Arc::new(u.data), codec, width: u.width, height: u.height });
                    }
                }
            }
        } else {
            let Some(lv) = st.last_video_ts else { return };
            if st.gate.is_some() || st.drop_audio || raw.len() <= 16 || raw[5] != 0 { return; } // AAC-LC only
            st.stat_audio += 1;
            st.queue.push(Item { ts: lv, video: false, key: false, data: Arc::new(raw[16..].to_vec()), codec: VideoCodec::H264, width: 0, height: 0 });
        }
        self.throttle(&mut st);
    }

    fn on_tick(&self) {
        let mut out: Vec<Item> = Vec::new();
        let mut end: Option<Option<String>> = None;
        {
            let _e = self.emit.lock().unwrap();
            {
                let mut st = self.st.lock().unwrap();
                let st = &mut *st;
                let now = now_ms();
                if st.refeed_pending { st.refeed_pending = false; self.refeed(st); }
                while !st.queue.is_empty() && (!st.paused || st.step_one) {
                    let it_ts = st.queue[0].ts;
                    let lr = st.last_released;
                    if !st.anchored || lr.is_none() || it_ts - lr.unwrap() > st.gap_ms() || it_ts < lr.unwrap() - 1000 { st.anchor_wall = now; st.anchor_ts = it_ts; st.anchored = true; }
                    let due = st.anchor_wall + ((it_ts - st.anchor_ts) as f64 / st.speed as f64) as i64;
                    if due > now && !st.step_one { break; }
                    if now - due > 1000 { st.anchor_wall = now; st.anchor_ts = it_ts; } // starved: don't burst to catch up
                    let it = st.queue.remove(0);
                    st.last_released = Some(it.ts);
                    if st.should_emit(&it) { out.push(it.clone()); }
                    let video = it.video;
                    st.remember(it);
                    if st.step_one && video { st.step_one = false; st.anchored = false; }
                }
                self.throttle(st);
                if let Some(at) = st.resume_sent_at {
                    if !st.feed_paused && now - at > RESUME_WATCH_MS {
                        // The resume brought nothing: start the feed afresh after what's queued.
                        st.resume_sent_at = None;
                        let from = st.last_queued_video_ts();
                        (self.log)(&format!("{} nothing {} ms after cmd:2: restarting the feed", self.tag, now - at));
                        if from > i64::MIN { self.start_feed(st, from + 1, false); }
                    }
                }
                if st.play_due_at != 0 && now >= st.play_due_at { self.send_play(st); }
                if let Some(f) = st.deferred_feed {
                    if now - st.last_feed_at >= MIN_FEED_GAP_MS { st.deferred_feed = None; self.start_feed(st, f, true); }
                }
                if st.feed != 0 && st.gate.is_some() && st.play_due_at == 0 && !st.got_any && !st.reasked && now - st.last_feed_at > REASK_MS {
                    // Still nothing: end here, and the player reopens it on a fresh connection, at the latest place
                    // asked for.
                    st.reasked = true;
                    (self.log)(&format!("{} nothing from the HomeBase {} ms after asking: stuck on this connection", self.tag, now - st.last_feed_at));
                    end = Some(Some(STUCK.to_string()));
                }
                if st.feed != 0 && st.gate.is_some() && now - st.awaiting_since > NO_FOOTAGE_MS {
                    end = Some(Some("the HomeBase sent no footage for that time".into()));
                } else if st.feed != 0 && st.gate.is_none() && !st.paused && st.queue.is_empty() && now - st.last_frame_at > IDLE_END_MS {
                    end = Some(None);
                }
            }
            for it in out {
                if it.video { self.sink.on_video(it.codec, it.key, it.ts, it.width.max(0) as u32, it.height.max(0) as u32, it.data.as_ref().clone()); }
                else { self.sink.on_audio(it.ts, it.data.as_ref().clone(), AudioCodec::AacLc); }
            }
        }
        if let Some(e) = end { self.stop(e, true); }
    }

    fn seek(&self, t: i64, hold: bool) {
        if self.stopped.load(Ordering::Acquire) || t >= now_ms() { return; }
        let _e = self.emit.lock().unwrap();
        {
            let mut st = self.st.lock().unwrap();
            let st = &mut *st;
            st.configured = false;
            st.paused = hold || st.user_paused;
            st.step_one = true;
            st.anchored = false;
            let mut all: Vec<Item> = Vec::with_capacity(st.history.len() + st.queue.len());
            all.append(&mut st.history);
            all.append(&mut st.queue);
            let k = all.iter().rposition(|i| i.key && i.ts <= t);
            let in_buffer = k.map(|k| all[k].ts >= t - 6_000).unwrap_or(false) && st.last_queued_ts >= t && st.gate.is_none();
            let hit = if in_buffer { None } else { st.cached_at(t) };
            if let Some((si, sk)) = hit {
                let seg = st.segments.remove(si);
                (self.log)(&format!("{} seek: from cache (keyframe {} ms before, {} ms cached ahead)", self.tag, t - seg.items[sk].ts, seg.items.last().unwrap().ts - t));
                st.keep(&all);
                self.halt(st);
                st.gate = None;
                // A scrub's feed still waiting its turn is for a place we're no longer going to.
                st.deferred_feed = None;
                st.play_due_at = 0;
                st.history = seg.items[..sk].to_vec();
                st.history_bytes = st.history.iter().map(|i| i.data.len()).sum();
                st.queue = seg.items[sk..].to_vec();
                st.last_released = None;
                // Continue from the HomeBase at the cached footage's last keyframe (seamless).
                let resume = st.cut_at_last_key();
                st.last_video_ts = st.queue.iter().rev().find(|i| i.video).map(|i| i.ts);
                if resume.is_some() { st.restart_at = resume; }
                self.throttle(st);
            } else if in_buffer {
                let k = k.unwrap();
                (self.log)(&format!("{} seek: from buffer (keyframe {} ms before)", self.tag, t - all[k].ts));
                st.queue = all.split_off(k);
                st.history = all;
                st.history_bytes = st.history.iter().map(|i| i.data.len()).sum();
                st.last_released = None;
                self.throttle(st);
            } else if st.gate.map(|g| g.seek && feed_goes_to(g.from, t)).unwrap_or(false) {
                // The play under way (or waiting its turn) is already for this place, e.g. the open a hold-seek
                // follows at once: its answer is this seek's. Asking again would wait out MIN_FEED_GAP_MS, drop that
                // answer meanwhile and play twice (~1.8 s later).
                (self.log)(&format!("{} seek: the play under way is for there", self.tag));
            } else {
                (self.log)(&format!("{} seek: refeed from the HomeBase", self.tag));
                st.keep(&all);
                st.queue.clear(); st.history.clear(); st.history_bytes = 0;
                st.last_released = None; st.last_queued_ts = i64::MIN; st.last_video_ts = None;
                self.start_feed(st, (t.div_euclid(1000) - PRE_ROLL_S) * 1000, true);
            }
        }
        self.sink.on_flush();
    }

    fn set_speed(&self, v: i32) {
        let mut st = self.st.lock().unwrap();
        if !self.stopped.load(Ordering::Acquire) && SPEEDS.contains(&v) && v != st.speed { st.speed = v; st.anchored = false; self.refeed(&mut st); }
    }
    fn set_audio(&self, on: bool) {
        let mut st = self.st.lock().unwrap();
        if !self.stopped.load(Ordering::Acquire) { st.want_audio = on; self.refeed(&mut st); }
    }
    fn pause(&self) { let mut st = self.st.lock().unwrap(); st.paused = true; st.user_paused = true; }
    fn resume(&self) {
        let mut st = self.st.lock().unwrap();
        if !self.stopped.load(Ordering::Acquire) { st.user_paused = false; st.paused = false; st.anchored = false; }
    }

    fn stop(&self, error: Option<String>, notify: bool) {
        if self.stopped.swap(true, Ordering::AcqRel) { return; }
        self.guards.lock().unwrap().clear();
        {
            let mut a = active().lock().unwrap();
            if a.get(&self.station_sn).map(|w| w.as_ptr() == self as *const Player).unwrap_or(false) { a.remove(&self.station_sn); }
        }
        let (first, v, au, dropped, feeds) = {
            let mut st = self.st.lock().unwrap();
            self.halt(&mut st);
            // Let go of the footage now (the handle may outlive us).
            st.queue.clear(); st.history.clear(); st.history_bytes = 0; st.segments.clear();
            (st.first_ms, st.stat_video, st.stat_audio, st.assembler.dropped, st.stat_feeds)
        };
        (self.log)(&format!("{} stopped after {} s: first frame {:?} ms, {v} video, {au} audio, {dropped} dropped, {feeds} feeds{}",
            self.tag, (now_ms() - self.t0) / 1000, first, error.as_ref().map(|e| format!(", {e}")).unwrap_or_default()));
        if notify { self.sink.on_end(error); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seek_to_where_the_play_under_way_goes_asks_nothing_new() {
        let t = 1_765_000_123_456;
        // The open asks for whole seconds (begin_time), and a hold-seek to the same time follows at once.
        assert!(feed_goes_to(t / 1000 * 1000, t));
        // A seek's own play starts 2 s early: a second seek anywhere in that pre-roll is the same place.
        assert!(feed_goes_to(t - 2_000, t));
        assert!(!feed_goes_to(t - 2_001, t));
        // Before where the play starts: its first keyframe would be past the time asked for.
        assert!(!feed_goes_to(t + 1, t));
    }
}
