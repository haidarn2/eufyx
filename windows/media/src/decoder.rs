//! The video decoder: access units in (any thread), NV12 frames out at their presentation time.
//!
//! Frames are queued compressed and decoded just ahead of when they're due (a few ms: hardware decodes a 4K
//! picture in about that), then handed out at their due time. So the jitter buffer holds compressed data, not
//! decoded surfaces: little memory, and the decoder's surface pool never runs dry however much is buffered.
//!
//! Backends, best first:
//! - H.265: the GPU's video decoder driven directly ([`crate::hevc_dxva`]), then an HEVC decoder MFT (hardware,
//!   then software) if one is installed (the HEVC Video Extensions);
//! - H.264: Microsoft's H.264 decoder MFT with D3D11 acceleration, then the same MFT in software.
//!
//! A new codec, a decoder error or a hardware failure rebuilds the backend at the next keyframe. After a flush or
//! an error, frames are skipped until a keyframe. The queue is bounded: past 90 frames it drops to the next
//! keyframe, like the Android decoder.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use eufy_core::api::VideoCodec;

use crate::frame::VideoFrame;
use crate::gpu::Gpu;
use crate::hevc_dxva::HevcDxva;
use crate::mft::MftDecoder;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    CreateEventW, CreateWaitableTimerExW, SetEvent, SetWaitableTimer, WaitForMultipleObjects, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
    INFINITE, TIMER_ALL_ACCESS,
};

use crate::util::now_ns;

pub(crate) enum DecodeError {
    /// This picture can't be decoded (missing references, bad headers): skip to the next keyframe.
    NeedKey(String),
    /// The decoder itself failed: rebuild it at the next keyframe.
    Fatal(String),
}

pub(crate) trait Backend: Send {
    fn name(&self) -> &'static str;
    fn hardware(&self) -> bool;
    /// Decode one access unit; finished pictures (in display order) are appended to `out`.
    fn decode(&mut self, au: &[u8], keyframe: bool, ts_ms: i64, out: &mut Vec<VideoFrame>) -> Result<(), DecodeError>;
    /// Forget everything (a seek): the next picture is a keyframe.
    fn flush(&mut self);
    /// Output whatever is still held for reordering.
    fn drain(&mut self, out: &mut Vec<VideoFrame>);
}

/// Hears what the decoder does. Called on the decoder thread: return quickly.
pub trait DecoderListener: Send + Sync {
    /// The displayed picture size changed.
    fn on_video_size(&self, _width: u32, _height: u32) {}
    /// A picture is due on screen now (the newest; show it at the next opportunity).
    fn on_frame(&self, _frame: VideoFrame) {}
    /// No decoder could be made for the stream.
    fn on_error(&self, _message: &str) {}
}

/// Counters (cumulative) and recent timings.
#[derive(Clone, Debug, Default)]
pub struct DecoderStats {
    pub decoder: String,
    pub hardware: bool,
    pub frames_in: u64,
    pub frames_out: u64,
    pub dropped: u64,
    /// Decode call time (CPU side: submit → returned), average over recent frames, ms.
    pub decode_ms: f64,
    /// Submit → GPU finished (only while measuring), average over recent frames, ms.
    pub gpu_decode_ms: f64,
    /// Due → handed out (how late frames were published), average, ms.
    pub publish_late_ms: f64,
    /// How long before its due time a frame is decoded, ms.
    pub lead_ms: f64,
}

struct Au {
    codec: VideoCodec,
    key: bool,
    ts: i64,
    width: u32,
    height: u32,
    data: Vec<u8>,
    present_ns: i64,
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Au>,
    skip_to_key: bool,
    flush: bool,
    quit: bool,
}

struct Shared {
    q: Mutex<Queue>,
    /// Auto-reset: something was queued (or a flush / quit).
    wake: HANDLE,
    listener: Arc<dyn DecoderListener>,
    gpu: Arc<Gpu>,
    measure: AtomicBool,
    frames_in: AtomicU64,
    frames_out: AtomicU64,
    dropped: AtomicU64,
    stats: Mutex<DecoderStats>,
    last_out_ns: AtomicI64,
}

// The event handle is used from any thread.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    fn notify(&self) {
        unsafe { let _ = SetEvent(self.wake); }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe { let _ = CloseHandle(self.wake); }
    }
}

pub struct VideoDecoder {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

const MAX_QUEUE: usize = 90;

impl VideoDecoder {
    pub fn new(gpu: Arc<Gpu>, listener: Arc<dyn DecoderListener>) -> VideoDecoder {
        let shared = Arc::new(Shared {
            q: Mutex::new(Queue::default()),
            wake: unsafe { CreateEventW(None, false, false, None) }.expect("event"),
            listener,
            gpu,
            measure: AtomicBool::new(false),
            frames_in: AtomicU64::new(0),
            frames_out: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            stats: Mutex::new(DecoderStats::default()),
            last_out_ns: AtomicI64::new(0),
        });
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("video-decoder".into()).spawn(move || run(s)).expect("decoder thread");
        VideoDecoder { shared, thread: Some(thread) }
    }

    /// Measure GPU decode time per frame (waits for each decode to finish: for diagnostics). Applies to
    /// decoders made after the call.
    pub fn set_measure(&self, on: bool) { self.shared.measure.store(on, Ordering::Relaxed) }

    /// Queue one access unit, due on screen at `present_ns` ([`crate::now_ns`] clock). Any thread; never blocks
    /// for long.
    #[allow(clippy::too_many_arguments)]
    pub fn submit(&self, codec: VideoCodec, keyframe: bool, timestamp_ms: i64, width: u32, height: u32, data: Vec<u8>, present_ns: i64) {
        self.shared.frames_in.fetch_add(1, Ordering::Relaxed);
        let mut q = self.shared.q.lock().unwrap();
        // Never let the queue grow without bound (decoder stalled): keep from the last keyframe, and once frames
        // have been dropped drop the rest of that group too (they'd decode against a missing reference).
        if q.pending.len() > MAX_QUEUE {
            if keyframe {
                let n = q.pending.len() as u64;
                self.shared.dropped.fetch_add(n, Ordering::Relaxed);
                q.pending.clear();
            } else {
                q.skip_to_key = true;
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
        if q.skip_to_key {
            if !keyframe {
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                return;
            }
            q.skip_to_key = false;
        }
        q.pending.push_back(Au { codec, key: keyframe, ts: timestamp_ms, width, height, data, present_ns });
        drop(q);
        self.shared.notify();
    }

    /// Drop everything queued and in the decoder (a seek). The next frame decoded is a keyframe.
    pub fn flush(&self) {
        let mut q = self.shared.q.lock().unwrap();
        q.pending.clear();
        q.skip_to_key = false;
        q.flush = true;
        drop(q);
        self.shared.notify();
    }

    pub fn frames_in(&self) -> u64 { self.shared.frames_in.load(Ordering::Relaxed) }
    pub fn frames_out(&self) -> u64 { self.shared.frames_out.load(Ordering::Relaxed) }
    pub fn dropped(&self) -> u64 { self.shared.dropped.load(Ordering::Relaxed) }
    /// Frames waiting to be decoded.
    pub fn queued(&self) -> usize { self.shared.q.lock().unwrap().pending.len() }

    pub fn stats(&self) -> DecoderStats {
        let mut s = self.shared.stats.lock().unwrap().clone();
        s.frames_in = self.frames_in();
        s.frames_out = self.frames_out();
        s.dropped = self.dropped();
        s
    }

    pub fn decoder_name(&self) -> String { self.shared.stats.lock().unwrap().decoder.clone() }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        self.shared.q.lock().unwrap().quit = true;
        self.shared.notify();
        if let Some(t) = self.thread.take() {
            // (The last owner can be a listener running on the decoder thread itself: don't join it then.)
            if t.thread().id() != std::thread::current().id() {
                let _ = t.join();
            }
        }
    }
}

/// Exponential averages for the stats.
struct Avg(f64, bool);
impl Avg {
    fn add(&mut self, v: f64) {
        if !self.1 { self.0 = v; self.1 = true } else { self.0 += (v - self.0) * 0.05 }
    }
}

struct Worker {
    s: Arc<Shared>,
    backend: Option<Box<dyn Backend>>,
    codec: Option<VideoCodec>,
    need_key: bool,
    /// Consecutive failures of hardware backends per codec (H.264, H.265): past 2, software is used.
    hw_failures: [u32; 2],
    /// Decoded, waiting for their due time: (frame, due).
    ready: VecDeque<(VideoFrame, i64)>,
    /// Due times by timestamp, for the output side.
    due: VecDeque<(i64, i64)>,
    out: Vec<VideoFrame>,
    size: (u32, u32),
    decode_avg: Avg,
    gpu_avg: Avg,
    late_avg: Avg,
    /// Recent worst decode time (ns), decaying: sets how early frames are decoded.
    worst_ns: f64,
    error_reported: bool,
}

const MIN_LEAD_NS: i64 = 6_000_000;
const MAX_LEAD_NS: i64 = 40_000_000;

fn run(s: Arc<Shared>) {
    crate::util::com_init();
    crate::util::mmcss("Playback");
    let mut w = Worker {
        s: s.clone(),
        backend: None,
        codec: None,
        need_key: true,
        hw_failures: [0; 2],
        ready: VecDeque::new(),
        due: VecDeque::with_capacity(128),
        out: Vec::with_capacity(4),
        size: (0, 0),
        decode_avg: Avg(0.0, false),
        gpu_avg: Avg(0.0, false),
        late_avg: Avg(0.0, false),
        worst_ns: 4_000_000.0,
        error_reported: false,
    };
    let timer = unsafe { CreateWaitableTimerExW(None, windows::core::PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }.ok();
    let mut q = s.q.lock().unwrap();
    loop {
        if q.quit {
            if let Some(t) = timer { unsafe { let _ = CloseHandle(t); } }
            break;
        }
        if q.flush {
            q.flush = false;
            drop(q);
            if let Some(b) = w.backend.as_mut() { b.flush(); }
            w.ready.clear();
            w.due.clear();
            w.need_key = true;
            q = s.q.lock().unwrap();
            continue;
        }
        let now = now_ns();
        let lead = w.lead();
        let next_in = q.pending.front().map(|a| a.present_ns - lead);
        let next_out = w.ready.front().map(|r| r.1);
        // A picture that's due goes out first; then the next one is decoded.
        if next_out.is_some_and(|t| t <= now + 500_000) {
            let more = !q.pending.is_empty();
            drop(q);
            w.publish(now, more);
            q = s.q.lock().unwrap();
            continue;
        }
        if next_in.is_some_and(|t| t <= now) {
            let au = q.pending.pop_front().unwrap();
            let more = !q.pending.is_empty();
            drop(q);
            w.decode(au, more);
            q = s.q.lock().unwrap();
            continue;
        }
        let wake = match (next_in, next_out) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        // Sleep until then (a high-resolution timer: the default 15.6 ms timer tick would show frames late) or
        // until something is queued. The event is auto-reset and set after queueing, so no wake-up is lost.
        drop(q);
        unsafe {
            match (wake, timer) {
                (Some(t), Some(tm)) => {
                    let due = -((t - now).clamp(50_000, 100_000_000) / 100);
                    if SetWaitableTimer(tm, &due, 0, None, None, false).is_ok() {
                        WaitForMultipleObjects(&[s.wake, tm], false, INFINITE);
                    } else {
                        WaitForSingleObject(s.wake, ((t - now) / 1_000_000).clamp(1, 100) as u32);
                    }
                }
                (Some(t), None) => {
                    WaitForSingleObject(s.wake, ((t - now) / 1_000_000).clamp(1, 100) as u32);
                }
                (None, _) => {
                    WaitForSingleObject(s.wake, INFINITE);
                }
            }
        }
        q = s.q.lock().unwrap();
    }
}

impl Worker {
    fn lead(&self) -> i64 { ((self.worst_ns * 1.5) as i64 + 2_000_000).clamp(MIN_LEAD_NS, MAX_LEAD_NS) }

    fn make_backend(&mut self, codec: VideoCodec, w: u32, h: u32) -> Option<Box<dyn Backend>> {
        let gpu = self.s.gpu.clone();
        let measure = self.s.measure.load(Ordering::Relaxed);
        let ci = (codec == VideoCodec::H265) as usize;
        let hw_ok = self.hw_failures[ci] < 2;
        let mut errors = Vec::new();
        if hw_ok && codec == VideoCodec::H265 && HevcDxva::supported(&gpu) {
            match HevcDxva::new(gpu.clone(), measure) {
                Ok(b) => return Some(Box::new(b)),
                Err(e) => errors.push(format!("D3D11 HEVC: {e}")),
            }
        }
        if hw_ok {
            match MftDecoder::new(gpu.clone(), codec, true, w, h, measure) {
                Ok(b) => return Some(Box::new(b)),
                Err(e) => errors.push(format!("hardware MFT: {e}")),
            }
        }
        match MftDecoder::new(gpu, codec, false, w, h, measure) {
            Ok(b) => Some(Box::new(b)),
            Err(e) => {
                errors.push(format!("software MFT: {e}"));
                if !self.error_reported {
                    self.error_reported = true;
                    let msg = format!("Can't decode {codec:?} {w}x{h}: {}", errors.join("; "));
                    self.s.listener.on_error(&msg);
                }
                None
            }
        }
    }

    fn decode(&mut self, au: Au, more: bool) {
        if self.need_key && !au.key {
            if trace_on() {
                log(&format!("video: skip ts {} (waiting for a keyframe)", au.ts));
            }
            self.s.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if au.key && (self.backend.is_none() || self.codec != Some(au.codec)) {
            if let Some(mut b) = self.backend.take() {
                // Show what the old decoder still holds before switching.
                self.out.clear();
                b.drain(&mut self.out);
                self.queue_out();
            }
            self.backend = self.make_backend(au.codec, au.width, au.height);
            self.codec = Some(au.codec);
            if let Some(b) = &self.backend {
                self.error_reported = false;
                let mut st = self.s.stats.lock().unwrap();
                st.decoder = b.name().to_string();
                st.hardware = b.hardware();
            }
        }
        let Some(backend) = self.backend.as_mut() else {
            self.s.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        self.need_key = false;
        if self.due.len() >= 128 { self.due.pop_front(); }
        self.due.push_back((au.ts, au.present_ns));
        self.out.clear();
        let t0 = now_ns();
        if trace_on() {
            log(&format!("video: decode ts {} key {} ({} bytes) due in {:.1} ms", au.ts, au.key, au.data.len(), (au.present_ns - t0) as f64 / 1e6));
        }
        let r = backend.decode(&au.data, au.key, au.ts, &mut self.out);
        let took = (now_ns() - t0) as f64;
        self.decode_avg.add(took / 1e6);
        self.worst_ns = (self.worst_ns * 0.98).max(took).max(1_000_000.0);
        match r {
            Ok(()) => {
                let ci = (au.codec == VideoCodec::H265) as usize;
                if !self.out.is_empty() && backend.hardware() { self.hw_failures[ci] = 0; }
            }
            Err(DecodeError::NeedKey(m)) => {
                log(&format!("video: skipping to the next keyframe: {m}"));
                self.need_key = true;
                self.s.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(DecodeError::Fatal(m)) => {
                log(&format!("video: decoder {} failed: {m}", backend.name()));
                let ci = (au.codec == VideoCodec::H265) as usize;
                if backend.hardware() { self.hw_failures[ci] += 1; }
                self.backend = None;
                self.need_key = true;
                self.s.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        for f in &self.out {
            if f.decode_done_ns > 0 && f.decode_start_ns > 0 {
                self.gpu_avg.add((f.decode_done_ns - f.decode_start_ns) as f64 / 1e6);
            }
        }
        self.queue_out();
        let _ = more;
        let mut st = self.s.stats.lock().unwrap();
        st.decode_ms = self.decode_avg.0;
        st.gpu_decode_ms = self.gpu_avg.0;
        st.lead_ms = self.lead() as f64 / 1e6;
    }

    fn queue_out(&mut self) {
        for f in self.out.drain(..) {
            let due = self.due.iter().rev().find(|d| d.0 == f.timestamp_ms).map(|d| d.1).unwrap_or_else(now_ns);
            // Keep the ready list in due order (reordered streams can come out of order).
            let pos = self.ready.iter().position(|r| r.1 > due).unwrap_or(self.ready.len());
            self.ready.insert(pos, (f, due));
        }
    }

    fn publish(&mut self, now: i64, more_input: bool) {
        while let Some((_, due)) = self.ready.front() {
            if *due > now + 500_000 {
                break;
            }
            let (mut f, due) = self.ready.pop_front().unwrap();
            // Far behind with more coming: skip this picture rather than show it late (but never leave the screen
            // without a new picture for over half a second). A newer one also due now replaces it outright.
            let newer_ready = self.ready.front().is_some_and(|r| r.1 <= now);
            let starving = now - self.s.last_out_ns.load(Ordering::Relaxed) > 500_000_000;
            if newer_ready || (now - due > 250_000_000 && more_input && !starving) {
                if trace_on() {
                    log(&format!("video: drop ts {} ({:.1} ms late, newer ready {newer_ready})", f.timestamp_ms, (now - due) as f64 / 1e6));
                }
                self.s.dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            f.published_ns = now_ns();
            if trace_on() {
                log(&format!("video: show ts {} ({}x{}) {:.1} ms after due", f.timestamp_ms, f.width, f.height, (f.published_ns - due) as f64 / 1e6));
            }
            self.late_avg.add((f.published_ns - due).max(0) as f64 / 1e6);
            if (f.width, f.height) != self.size {
                self.size = (f.width, f.height);
                self.s.listener.on_video_size(f.width, f.height);
            }
            self.s.frames_out.fetch_add(1, Ordering::Relaxed);
            self.s.last_out_ns.store(f.published_ns, Ordering::Relaxed);
            self.s.stats.lock().unwrap().publish_late_ms = self.late_avg.0;
            self.s.listener.on_frame(f);
        }
    }
}

pub(crate) fn trace_on() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("EUFY_MEDIA_TRACE").is_some())
}

pub(crate) fn log(msg: &str) {
    if std::env::var_os("EUFY_MEDIA_LOG").is_some() || cfg!(debug_assertions) {
        eprintln!("[eufy-media] {msg}");
    }
}
