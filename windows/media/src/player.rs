//! One on-screen stream: a port of the Android app's StreamPlayer.kt.
//!
//! Receives a backend stream as a [`MediaSink`], paces it ([`Pacer`]: pictures and sound each on their own) and
//! drives the [`VideoDecoder`] and [`AudioPlayer`]. Live and 24/7 playback work the same way (both arrive in real
//! time). The UI reads [`StreamPlayer::state`] (a cheap snapshot) and [`StreamPlayer::latest_frame`], and is told
//! about each new frame through [`StreamPlayer::set_frame_callback`].
//!
//! Every call into the backend's stream (open, seek, speed, pause, close) runs on one control thread, in order,
//! so the UI thread never waits on network or stream locks; back-to-back seeks collapse into the last.
//!
//! Each stream feeds the player through its own feed; only the active one reaches the decoder. [`StreamPlayer::
//! handover`] opens a replacement stream alongside the current one and switches to it on its first keyframe, so
//! the picture keeps going (e.g. the network changed: the old stream plays on until the new one is ready).

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};

use eufy_core::api::{AudioCodec, MediaSink, StreamHandle, VideoCodec};

use crate::audio::{AudioPlayer, AudioStats};
use crate::decoder::{DecoderListener, DecoderStats, VideoDecoder};
use crate::frame::VideoFrame;
use crate::gpu::Gpu;
use crate::pacer::Pacer;
use crate::util::now_ns;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Connecting,
    Playing,
    Ended,
    Error,
}

/// What the UI shows about a stream. Built on demand by [`StreamPlayer::state`].
#[derive(Clone, Debug, Default)]
pub struct PlayerState {
    pub phase: Phase,
    pub width: u32,
    pub height: u32,
    /// The stream timestamp of the picture on screen (recorded epoch ms in playback).
    pub position_ms: i64,
    /// Stream start (or handover) to first picture, ms.
    pub first_frame_ms: i64,
    pub jitter_ms: i32,
    pub fps: f64,
    pub dropped: u64,
    /// (Static names: the snapshot is taken several times a frame and copies no text.)
    pub decoder: &'static str,
    pub error: Option<String>,
    /// A seek (or a stream start at a time) is on its way: the stream timestamp it's going to.
    pub seeking_to: Option<i64>,
    /// A handover is under way (the replacement hasn't shown a picture yet).
    pub handing_over: bool,
    /// The sound's queue, rate and glitches; None before any sound.
    pub audio: Option<AudioStats>,
    /// Media bytes received by the stream on screen.
    pub rx_bytes: u64,
    /// When the on-screen stream's last video frame arrived ([`crate::now_ns`]; 0 = none yet).
    pub last_video_ns: i64,
    /// Gaps of over a second between video frames while playing, the longest, and when the last one ended (epoch ms).
    pub stalls: u32,
    pub longest_stall_ms: i64,
    pub last_stall_at_ms: i64,
    pub muted: bool,
}

/// The fields kept under the state lock (the rest are atomics, merged into the snapshot).
#[derive(Clone, Default)]
struct Core {
    phase: Phase,
    width: u32,
    height: u32,
    position_ms: i64,
    first_frame_ms: i64,
    jitter_ms: i32,
    fps: f64,
    dropped: u64,
    decoder: &'static str,
    error: Option<String>,
    seeking_to: Option<i64>,
    handing_over: bool,
}

type ControlOp = Box<dyn FnOnce(&mut Control) + Send>;

/// Owned by the control thread.
#[derive(Default)]
struct Control {
    handle: Option<Box<dyn StreamHandle>>,
    /// A replacement being opened by [`StreamPlayer::handover`], until its first keyframe.
    candidate: Option<Box<dyn StreamHandle>>,
}

#[derive(Default)]
struct Feeds {
    active: Option<Arc<Feed>>,
    pending: Option<Arc<Feed>>,
}

struct Ui {
    last_ui: i64,
    last_out: u64,
    last_out_ns: i64,
}

type FrameCallback = Arc<dyn Fn() + Send + Sync>;
type ResultCallback = Box<dyn FnOnce(bool) + Send>;

struct Inner {
    me: Weak<Inner>,
    core: Mutex<Core>,
    pacer: Mutex<Pacer>,
    /// Sound's own clock: it comes 0.1-0.6 s behind the picture with the same timestamp, in bursts of its own, so
    /// it gets its own adaptive buffer (its timestamps still show where a real hole is).
    sound_pacer: Mutex<Pacer>,
    audio: AudioPlayer,
    video: VideoDecoder,
    feeds: Mutex<Feeds>,
    control: Mutex<Option<mpsc::Sender<ControlOp>>>,
    generation: AtomicU64,
    pending_seek: Mutex<Option<(i64, bool)>>,
    rx_bytes: AtomicU64,
    last_video_ns: AtomicI64,
    stalls: AtomicU32,
    longest_stall_ms: AtomicI64,
    last_stall_at_ms: AtomicI64,
    started_ns: AtomicI64,
    speed: AtomicU64,
    seek_asked_ns: AtomicI64,
    last_key_in_ns: AtomicI64,
    ui: Mutex<Ui>,
    latest: Mutex<Option<VideoFrame>>,
    frame_serial: AtomicU64,
    on_frame: Mutex<Option<FrameCallback>>,
    /// Gets the active stream's frames too (see [`StreamPlayer::set_tap`]).
    tap: Mutex<Option<Arc<dyn MediaSink>>>,
}

/// One on-screen stream. Cheap to share (`Clone` shares the same player).
#[derive(Clone)]
pub struct StreamPlayer {
    inner: Arc<Inner>,
    _owner: Arc<Owner>,
}

/// Releases the player when the last [`StreamPlayer`] clone goes.
struct Owner(Weak<Inner>);
impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(i) = self.0.upgrade() {
            i.stop_stream();
            // Ends the control thread once it has run what's queued (the closes).
            i.control.lock().unwrap().take();
        }
    }
}

fn epoch_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl StreamPlayer {
    pub fn new(gpu: Arc<Gpu>) -> StreamPlayer {
        let inner = Arc::new_cyclic(|me: &Weak<Inner>| {
            let (tx, rx) = mpsc::channel::<ControlOp>();
            std::thread::Builder::new()
                .name("stream-control".into())
                .spawn(move || {
                    let mut c = Control::default();
                    while let Ok(op) = rx.recv() {
                        // A stream that panics mustn't take the control thread down.
                        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| op(&mut c)));
                    }
                    if let Some(h) = c.handle.take() { h.close(); }
                    if let Some(h) = c.candidate.take() { h.close(); }
                })
                .expect("control thread");
            Inner {
                me: me.clone(),
                core: Mutex::new(Core::default()),
                pacer: Mutex::new(Pacer::video()),
                sound_pacer: Mutex::new(Pacer::sound()),
                audio: AudioPlayer::new(),
                video: VideoDecoder::new(gpu, Arc::new(DecListener(me.clone()))),
                feeds: Mutex::new(Feeds::default()),
                control: Mutex::new(Some(tx)),
                generation: AtomicU64::new(0),
                pending_seek: Mutex::new(None),
                rx_bytes: AtomicU64::new(0),
                last_video_ns: AtomicI64::new(0),
                stalls: AtomicU32::new(0),
                longest_stall_ms: AtomicI64::new(0),
                last_stall_at_ms: AtomicI64::new(0),
                started_ns: AtomicI64::new(0),
                speed: AtomicU64::new(1f64.to_bits()),
                seek_asked_ns: AtomicI64::new(0),
                last_key_in_ns: AtomicI64::new(0),
                ui: Mutex::new(Ui { last_ui: 0, last_out: 0, last_out_ns: 0 }),
                latest: Mutex::new(None),
                frame_serial: AtomicU64::new(0),
                on_frame: Mutex::new(None),
                tap: Mutex::new(None),
            }
        });
        let owner = Arc::new(Owner(Arc::downgrade(&inner)));
        StreamPlayer { inner, _owner: owner }
    }

    /// A snapshot of the player for the UI (a few small copies; fine to call every frame).
    pub fn state(&self) -> PlayerState {
        let i = &self.inner;
        let c = i.core.lock().unwrap().clone();
        PlayerState {
            phase: c.phase,
            width: c.width,
            height: c.height,
            position_ms: c.position_ms,
            first_frame_ms: c.first_frame_ms,
            jitter_ms: c.jitter_ms,
            fps: c.fps,
            dropped: c.dropped,
            decoder: c.decoder,
            error: c.error,
            seeking_to: c.seeking_to,
            handing_over: c.handing_over,
            audio: i.audio.stats(),
            rx_bytes: i.rx_bytes.load(Ordering::Relaxed),
            last_video_ns: i.last_video_ns.load(Ordering::Relaxed),
            stalls: i.stalls.load(Ordering::Relaxed),
            longest_stall_ms: i.longest_stall_ms.load(Ordering::Relaxed),
            last_stall_at_ms: i.last_stall_at_ms.load(Ordering::Relaxed),
            muted: i.audio.muted(),
        }
    }

    /// The decoder's counters and timings (decode time, how late frames were handed out, ...).
    pub fn decoder_stats(&self) -> DecoderStats { self.inner.video.stats() }

    /// The newest picture due on screen (None before the first). Draw it with [`crate::VideoRenderer`]; holding it
    /// keeps its texture from being reused, so drop it once a newer one is drawn.
    pub fn latest_frame(&self) -> Option<VideoFrame> { self.inner.latest.lock().unwrap().clone() }

    /// Bumps with every new frame (compare to know whether to redraw).
    pub fn frame_serial(&self) -> u64 { self.inner.frame_serial.load(Ordering::Acquire) }

    /// Called (on the decoder thread) whenever a new frame is due, and (on a stream thread) when the stream fails,
    /// ends or a handover is given up, so a UI that only draws on demand still shows it: request a redraw from here
    /// (e.g. post a message or set an event), don't draw.
    pub fn set_frame_callback(&self, f: Option<Box<dyn Fn() + Send + Sync>>) {
        *self.inner.on_frame.lock().unwrap() = f.map(|f| Arc::from(f) as FrameCallback);
    }

    /// Also hand the frames of the stream on screen (as they arrive, before pacing) to `tap`, e.g. a
    /// [`crate::Recorder`]; None stops that. Only the active stream's frames go there (not a handover's
    /// replacement until it takes over).
    pub fn set_tap(&self, tap: Option<Arc<dyn MediaSink>>) { *self.inner.tap.lock().unwrap() = tap; }

    /// Measure decode timing per frame (diagnostics; see [`VideoDecoder::set_measure`]).
    pub fn set_measure(&self, on: bool) { self.inner.video.set_measure(on) }

    pub fn muted(&self) -> bool { self.inner.audio.muted() }
    pub fn set_muted(&self, muted: bool) { self.inner.audio.set_muted(muted) }

    /// Sound output gain (0.0 = decoded and paced but inaudible; see [`AudioPlayer::set_volume`]).
    pub fn set_volume(&self, volume: f32) { self.inner.audio.set_volume(volume) }

    /// Start showing a stream: `open` (run on the control thread) is given this player's sink for it and returns
    /// the backend's handle. `speed`: playback pace (1 live); `seeking_to`: the recorded time it starts at (shown as
    /// a seek until a picture from there is on screen).
    pub fn play<F>(&self, speed: i32, seeking_to: Option<i64>, open: F)
    where
        F: FnOnce(Arc<dyn MediaSink>) -> Box<dyn StreamHandle> + Send + 'static,
    {
        let i = &self.inner;
        i.stop_stream();
        let gen = i.generation.load(Ordering::SeqCst);
        i.set_speed_value(speed as f64);
        i.reset_pacers();
        i.started_ns.store(now_ns(), Ordering::Relaxed);
        i.last_video_ns.store(0, Ordering::Relaxed);
        {
            // The last frame stays on screen until the new stream's first: keep its size.
            let mut c = i.core.lock().unwrap();
            let (w, h) = (c.width, c.height);
            *c = Core { phase: Phase::Connecting, seeking_to, width: w, height: h, ..Default::default() };
        }
        i.seek_asked_ns.store(now_ns(), Ordering::Relaxed);
        let feed = Feed::new(i.me.clone());
        {
            let mut f = i.feeds.lock().unwrap();
            f.active = Some(feed.clone());
            f.pending = None;
        }
        let weak = i.me.clone();
        i.exec(move |c| {
            let Some(i) = weak.upgrade() else { return };
            if i.generation.load(Ordering::SeqCst) != gen {
                return;
            }
            match std::panic::catch_unwind(AssertUnwindSafe(|| open(feed as Arc<dyn MediaSink>))) {
                Ok(h) => c.handle = Some(h),
                Err(e) => {
                    let msg = panic_message(e);
                    {
                        let mut s = i.core.lock().unwrap();
                        let (w, h) = (s.width, s.height);
                        *s = Core { phase: Phase::Error, error: Some(msg), width: w, height: h, ..Default::default() };
                    }
                    i.wake();
                }
            }
        });
    }

    /// Open a replacement for the current stream and switch to it on its first keyframe; the current stream keeps
    /// playing meanwhile and is closed at the switch. If the current one dies first, the last picture stays until
    /// the replacement arrives. If the replacement fails, the current one carries on (or, if it's gone too, the
    /// error shows). A [`play`](Self::play) or [`stop`](Self::stop) meanwhile abandons it.
    ///
    /// `speed`: the replacement's pace (switching between live and a recording); `seeking_to`: the recorded time it
    /// starts at; `on_result` hears (on a stream thread) whether it took over (`true`) or failed before its first
    /// picture.
    pub fn handover<F>(&self, speed: Option<i32>, seeking_to: Option<i64>, on_result: Option<ResultCallback>, open: F)
    where
        F: FnOnce(Arc<dyn MediaSink>) -> Box<dyn StreamHandle> + Send + 'static,
    {
        let i = &self.inner;
        let gen = i.generation.load(Ordering::SeqCst);
        let feed = Feed::new(i.me.clone());
        *feed.speed.lock().unwrap() = speed;
        *feed.seeking_to.lock().unwrap() = seeking_to;
        *feed.on_result.lock().unwrap() = on_result;
        i.feeds.lock().unwrap().pending = Some(feed.clone());
        if seeking_to.is_some() {
            i.seek_asked_ns.store(now_ns(), Ordering::Relaxed);
        }
        {
            let mut c = i.core.lock().unwrap();
            c.handing_over = true;
            if seeking_to.is_some() { c.seeking_to = seeking_to; }
        }
        let weak = i.me.clone();
        i.exec(move |c| {
            let Some(i) = weak.upgrade() else { return };
            let still = i.feeds.lock().unwrap().pending.as_ref().is_some_and(|p| Arc::ptr_eq(p, &feed));
            if i.generation.load(Ordering::SeqCst) != gen || !still {
                return;
            }
            if let Some(h) = c.candidate.take() { h.close(); }
            match std::panic::catch_unwind(AssertUnwindSafe(|| open(feed.clone() as Arc<dyn MediaSink>))) {
                Ok(h) => c.candidate = Some(h),
                Err(e) => {
                    crate::decoder::log(&format!("handover: the replacement stream didn't open: {}", panic_message(e)));
                    i.drop_pending(&feed);
                    let _ = i.take_swallowed_end();
                    let active_ended = i.feeds.lock().unwrap().active.as_ref().is_some_and(|a| a.ended.load(Ordering::Relaxed));
                    if active_ended {
                        {
                            let mut s = i.core.lock().unwrap();
                            s.phase = Phase::Error;
                            s.error = Some("the replacement stream didn't open".into());
                        }
                        i.wake();
                    }
                    if let Some(cb) = feed.on_result.lock().unwrap().take() { cb(false); }
                }
            }
        });
    }

    /// Give up on a handover under way: the current stream carries on.
    pub fn cancel_handover(&self) {
        let i = &self.inner;
        let Some(feed) = i.feeds.lock().unwrap().pending.take() else { return };
        {
            let mut c = i.core.lock().unwrap();
            c.handing_over = false;
            if feed.seeking_to.lock().unwrap().is_some() { c.seeking_to = None; }
        }
        i.exec(|c| {
            if let Some(h) = c.candidate.take() { h.close(); }
        });
        // The current stream ended while the replacement was awaited: show that end now.
        if let Some(error) = i.take_swallowed_end() {
            i.ended(error);
        }
    }

    /// Playback: go to `timestamp_ms` (epoch ms); `hold` shows one frame and pauses. Back-to-back seeks collapse.
    pub fn seek(&self, timestamp_ms: i64, hold: bool) {
        let i = &self.inner;
        i.seek_asked_ns.store(now_ns(), Ordering::Relaxed);
        i.core.lock().unwrap().seeking_to = Some(timestamp_ms);
        *i.pending_seek.lock().unwrap() = Some((timestamp_ms, hold));
        let weak = i.me.clone();
        i.exec(move |c| {
            let Some(i) = weak.upgrade() else { return };
            let Some((t, h)) = i.pending_seek.lock().unwrap().take() else { return };
            // During a handover to a recording the seek is for the replacement, still opening.
            if let Some(s) = c.candidate.as_ref().or(c.handle.as_ref()) { s.seek(t, h); }
        });
    }

    pub fn set_speed(&self, speed: i32) {
        let i = &self.inner;
        i.set_speed_value(speed as f64);
        i.reset_pacers();
        if let Some(p) = i.feeds.lock().unwrap().pending.as_ref() {
            let mut s = p.speed.lock().unwrap();
            if s.is_some() { *s = Some(speed); }
        }
        i.exec(move |c| {
            if let Some(h) = &c.handle { h.set_speed(speed); }
            if let Some(h) = &c.candidate { h.set_speed(speed); }
        });
    }

    /// Sound on/off: mutes here and tells the stream (which may stop sending it).
    pub fn set_audio(&self, on: bool) {
        self.set_muted(!on);
        self.inner.exec(move |c| {
            if let Some(h) = &c.handle { h.set_audio(on); }
            if let Some(h) = &c.candidate { h.set_audio(on); }
        });
    }

    pub fn pause(&self) {
        self.inner.exec(|c| if let Some(h) = &c.handle { h.pause() });
    }

    pub fn resume(&self) {
        self.inner.reset_pacers();
        self.inner.exec(|c| if let Some(h) = &c.handle { h.resume() });
    }

    /// Stop the stream (the last picture stays available; its size is kept).
    pub fn stop(&self) { self.inner.stop_stream() }
}

fn panic_message(e: Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "the stream failed to open".into())
}

impl Inner {
    fn exec(&self, op: impl FnOnce(&mut Control) + Send + 'static) {
        if let Some(tx) = self.control.lock().unwrap().as_ref() {
            let _ = tx.send(Box::new(op));
        }
    }

    /// Tell the owner the state changed with no new frame to show for it (see `set_frame_callback`). Not under a lock.
    fn wake(&self) {
        let cb = self.on_frame.lock().unwrap().clone();
        if let Some(cb) = cb { cb(); }
    }

    fn speed(&self) -> f64 { f64::from_bits(self.speed.load(Ordering::Relaxed)) }
    fn set_speed_value(&self, v: f64) { self.speed.store(v.to_bits(), Ordering::Relaxed) }

    fn reset_pacers(&self) {
        let s = self.speed();
        self.pacer.lock().unwrap().reset(s);
        self.sound_pacer.lock().unwrap().reset(s);
    }

    /// The active stream's end that a handover held back (see `Feed::on_end`), once.
    fn take_swallowed_end(&self) -> Option<Option<String>> {
        let active = self.feeds.lock().unwrap().active.clone();
        active.and_then(|a| a.swallowed_end.lock().unwrap().take())
    }

    fn is_active(&self, f: &Feed) -> bool { self.feeds.lock().unwrap().active.as_ref().is_some_and(|a| std::ptr::eq(a.as_ref(), f)) }
    fn is_pending(&self, f: &Feed) -> bool { self.feeds.lock().unwrap().pending.as_ref().is_some_and(|a| std::ptr::eq(a.as_ref(), f)) }

    fn drop_pending(&self, f: &Feed) {
        {
            let mut feeds = self.feeds.lock().unwrap();
            if feeds.pending.as_ref().is_some_and(|p| std::ptr::eq(p.as_ref(), f)) {
                feeds.pending = None;
            }
        }
        {
            let mut c = self.core.lock().unwrap();
            c.handing_over = false;
            if f.seeking_to.lock().unwrap().is_some() { c.seeking_to = None; }
        }
        self.wake();
    }

    /// The replacement's first keyframe (network thread): make it the active stream.
    fn promote(&self, f: &Feed) -> bool {
        // Read before taking the replacement, so a stop that clears it after this still counts as a change.
        let gen = self.generation.load(Ordering::SeqCst);
        {
            let mut feeds = self.feeds.lock().unwrap();
            let Some(p) = feeds.pending.take_if(|p| std::ptr::eq(p.as_ref(), f)) else { return false };
            feeds.active = Some(p);
        }
        {
            // The replacement plays even if the old stream had already failed: clear that error.
            let mut c = self.core.lock().unwrap();
            let failed = matches!(c.phase, Phase::Error | Phase::Ended);
            c.handing_over = false;
            if failed {
                c.phase = Phase::Connecting;
                c.error = None;
            }
        }
        self.started_ns.store(now_ns(), Ordering::Relaxed);
        self.last_video_ns.store(0, Ordering::Relaxed);
        // Keyframes seen so far were the old stream's: a late old frame mustn't count as the seek landing.
        self.last_key_in_ns.store(0, Ordering::Relaxed);
        if let Some(s) = *f.speed.lock().unwrap() {
            self.set_speed_value(s as f64);
        }
        self.reset_pacers(); // new timeline: the first frame shows at once
        // The old stream's pictures still queued go too (the last one shown stays up). A recording arrives ahead of
        // real time, so seconds of it wait here scheduled for later; left in, they played out before the new
        // stream's pictures (Android drew the two interleaved: going live flickered).
        self.video.flush();
        self.audio.flush();
        // A play() or stop since has closed the candidate: the swap mustn't close the newer stream.
        let weak = self.me.clone();
        self.exec(move |c| {
            if weak.upgrade().is_none_or(|i| i.generation.load(Ordering::SeqCst) != gen) { return; }
            let old = c.handle.take();
            c.handle = c.candidate.take();
            if let Some(h) = old { h.close(); }
        });
        crate::decoder::log("handover: switched to the new stream");
        if let Some(cb) = f.on_result.lock().unwrap().take() { cb(true); }
        true
    }

    fn stop_stream(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        *self.pending_seek.lock().unwrap() = None;
        {
            let mut f = self.feeds.lock().unwrap();
            f.active = None;
            f.pending = None;
        }
        {
            let mut c = self.core.lock().unwrap();
            c.handing_over = false;
            c.phase = Phase::Idle;
            c.seeking_to = None;
        }
        self.exec(|c| {
            if let Some(h) = c.handle.take() { h.close(); }
            if let Some(h) = c.candidate.take() { h.close(); }
        });
        self.video.flush();
        self.audio.flush();
    }

    fn video(&self, codec: VideoCodec, keyframe: bool, ts: i64, w: u32, h: u32, data: Vec<u8>) {
        let now = now_ns();
        let prev = self.last_video_ns.load(Ordering::Relaxed);
        if prev != 0 && self.core.lock().unwrap().phase == Phase::Playing {
            let gap_ms = (now - prev) / 1_000_000;
            if gap_ms > 1000 {
                self.stalls.fetch_add(1, Ordering::Relaxed);
                self.longest_stall_ms.fetch_max(gap_ms, Ordering::Relaxed);
                self.last_stall_at_ms.store(epoch_ms(), Ordering::Relaxed);
                crate::decoder::log(&format!("video resumed after a {gap_ms} ms gap"));
            }
        }
        self.last_video_ns.store(now, Ordering::Relaxed);
        if keyframe && self.core.lock().unwrap().seeking_to.is_some() {
            self.last_key_in_ns.store(now, Ordering::Relaxed);
        }
        let present = self.pacer.lock().unwrap().on_arrival(ts, now);
        self.video.submit(codec, keyframe, ts, w, h, data, present);
    }

    fn flushed(&self) {
        // A seek after the footage ended: the stream goes on (a small addition to the Kotlin original, where the
        // phase stayed ENDED while the new footage played).
        {
            let mut c = self.core.lock().unwrap();
            if c.phase == Phase::Ended {
                c.phase = Phase::Playing;
            }
        }
        self.reset_pacers();
        self.video.flush();
        self.audio.flush();
    }

    fn ended(&self, error: Option<String>) {
        {
            let mut c = self.core.lock().unwrap();
            c.seeking_to = None;
            match error {
                Some(e) => {
                    c.phase = Phase::Error;
                    c.error = Some(e);
                }
                None => c.phase = Phase::Ended,
            }
        }
        self.wake();
    }

    /// A picture went on screen (decoder thread).
    fn on_rendered(&self, ts: i64) {
        let now = now_ns();
        let mut c = self.core.lock().unwrap();
        // From the state, not a flag: a late frame of the previous stream can't leave the spinner up.
        if c.phase == Phase::Connecting {
            c.phase = Phase::Playing;
            c.error = None;
            c.first_frame_ms = (now - self.started_ns.load(Ordering::Relaxed)) / 1_000_000;
            c.decoder = self.video.decoder_name();
        }
        // The seek has landed once a picture near its target is on screen (not one from before it); only from a
        // keyframe that came in after the seek was asked, and not while a handover is under way. As a backstop,
        // 1.5 s after such a keyframe was shown (the HomeBase answers a time it has nothing for with the next
        // footage it has, however far).
        let asked = self.seek_asked_ns.load(Ordering::Relaxed);
        let key_in = self.last_key_in_ns.load(Ordering::Relaxed);
        let mut ui = self.ui.lock().unwrap();
        if let Some(target) = c.seeking_to {
            if !c.handing_over && key_in >= asked && ((ts - target).abs() < 20_000 || now - key_in > 1_500_000_000) {
                crate::decoder::log(&format!("seek shown {} ms after it was asked (keyframe in {} ms)", (now - asked) / 1_000_000, (key_in - asked) / 1_000_000));
                c.seeking_to = None;
                c.position_ms = ts;
                ui.last_ui = now;
            }
        }
        if now - ui.last_ui > 250_000_000 {
            let outs = self.video.frames_out();
            let fps = if ui.last_out_ns > 0 { (outs - ui.last_out) as f64 * 1e9 / (now - ui.last_out_ns) as f64 } else { 0.0 };
            ui.last_out = outs;
            ui.last_out_ns = now;
            ui.last_ui = now;
            c.position_ms = ts;
            c.jitter_ms = self.pacer.lock().unwrap().jitter_ms() as i32;
            c.fps = fps;
            c.dropped = self.video.dropped();
        }
    }
}

struct DecListener(Weak<Inner>);

impl DecoderListener for DecListener {
    fn on_video_size(&self, width: u32, height: u32) {
        if let Some(i) = self.0.upgrade() {
            let mut c = i.core.lock().unwrap();
            c.width = width;
            c.height = height;
        }
    }

    fn on_frame(&self, frame: VideoFrame) {
        let Some(i) = self.0.upgrade() else { return };
        let ts = frame.timestamp_ms;
        *i.latest.lock().unwrap() = Some(frame);
        i.frame_serial.fetch_add(1, Ordering::Release);
        // (The state first: the redraw this asks for should see the phase and position this frame brings.)
        i.on_rendered(ts);
        i.wake();
    }

    fn on_error(&self, message: &str) {
        if let Some(i) = self.0.upgrade() {
            {
                let mut c = i.core.lock().unwrap();
                c.phase = Phase::Error;
                c.error = Some(message.to_string());
                c.seeking_to = None;
            }
            i.wake();
        }
    }
}

/// One stream's way in: only the active feed reaches the decoder; a pending one waits for its first keyframe.
struct Feed {
    player: Weak<Inner>,
    ended: AtomicBool,
    /// An end (and its error) held back while a handover was under way: shown if the handover is given up.
    swallowed_end: Mutex<Option<Option<String>>>,
    /// A handover's replacement: its pace, where it starts, and who hears how it went.
    speed: Mutex<Option<i32>>,
    seeking_to: Mutex<Option<i64>>,
    on_result: Mutex<Option<ResultCallback>>,
}

impl Feed {
    fn new(player: Weak<Inner>) -> Arc<Feed> {
        Arc::new(Feed { player, ended: AtomicBool::new(false), swallowed_end: Mutex::new(None), speed: Mutex::new(None), seeking_to: Mutex::new(None), on_result: Mutex::new(None) })
    }
}

impl MediaSink for Feed {
    fn on_video(&self, codec: VideoCodec, keyframe: bool, timestamp_ms: i64, width: u32, height: u32, data: Vec<u8>) {
        let Some(p) = self.player.upgrade() else { return };
        if !p.is_active(self) && (!keyframe || !p.is_pending(self) || !p.promote(self)) {
            return;
        }
        p.rx_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
        let tap = p.tap.lock().unwrap().clone();
        if let Some(t) = tap { t.on_video(codec, keyframe, timestamp_ms, width, height, data.clone()); }
        p.video(codec, keyframe, timestamp_ms, width, height, data);
    }

    fn on_audio(&self, timestamp_ms: i64, data: Vec<u8>, codec: AudioCodec) {
        let Some(p) = self.player.upgrade() else { return };
        if !p.is_active(self) {
            return;
        }
        p.rx_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
        let tap = p.tap.lock().unwrap().clone();
        if let Some(t) = tap { t.on_audio(timestamp_ms, data.clone(), codec); }
        // How late sound has been arriving sets how much of it to keep queued.
        {
            let mut sp = p.sound_pacer.lock().unwrap();
            sp.on_arrival(timestamp_ms, now_ns());
            p.audio.set_target_delay_ms(sp.jitter_ms());
        }
        p.audio.submit(codec, data, timestamp_ms);
    }

    fn on_flush(&self) {
        if let Some(p) = self.player.upgrade() {
            if p.is_active(self) {
                p.flushed();
            }
        }
    }

    fn on_end(&self, error: Option<String>) {
        self.ended.store(true, Ordering::Relaxed);
        let Some(p) = self.player.upgrade() else { return };
        if p.is_active(self) {
            // Being replaced: keep the last picture until the replacement arrives instead of an error. Kept first,
            // so a handover given up meanwhile still finds it (whichever takes it shows it).
            *self.swallowed_end.lock().unwrap() = Some(error);
            if p.feeds.lock().unwrap().pending.is_some() {
                return;
            }
            let held = self.swallowed_end.lock().unwrap().take();
            if let Some(error) = held {
                p.ended(error);
            }
        } else if p.is_pending(self) {
            p.drop_pending(self);
            // (The replacement's end is shown instead of one the active stream held back.)
            let _ = p.take_swallowed_end();
            crate::decoder::log(&format!("handover: the replacement stream ended before its first picture: {error:?}"));
            let active_ended = p.feeds.lock().unwrap().active.as_ref().is_some_and(|a| a.ended.load(Ordering::Relaxed));
            if active_ended {
                p.ended(error);
            }
            if let Some(cb) = self.on_result.lock().unwrap().take() { cb(false); }
        }
    }
}
