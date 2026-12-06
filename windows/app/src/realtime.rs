//! Re-times a stream that arrives faster than real time (a downloaded event recording) so frames reach the player
//! at the pace they were recorded (Android's RealtimeSink). Bounded input (one recording), so the queue may hold it all.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eufy_core::{AudioCodec, MediaSink, StreamHandle, VideoCodec};

enum Item {
    V(VideoCodec, bool, i64, u32, u32, Vec<u8>),
    A(i64, Vec<u8>, AudioCodec),
    End(Option<String>),
}

impl Item {
    fn ts(&self) -> i64 {
        match self {
            Item::V(_, _, t, ..) => *t,
            Item::A(t, ..) => *t,
            Item::End(_) => i64::MAX,
        }
    }
}

struct Shared {
    q: Mutex<VecDeque<Item>>,
    cv: Condvar,
    closed: AtomicBool,
    paused: AtomicBool,
    rebase: AtomicBool,
}

pub struct RealtimeSink {
    s: Arc<Shared>,
    out: Arc<dyn MediaSink>,
}

impl RealtimeSink {
    pub fn new(out: Arc<dyn MediaSink>) -> Arc<RealtimeSink> {
        let s = Arc::new(Shared { q: Mutex::new(VecDeque::new()), cv: Condvar::new(), closed: AtomicBool::new(false), paused: AtomicBool::new(false), rebase: AtomicBool::new(false) });
        let (s2, o2) = (s.clone(), out.clone());
        std::thread::Builder::new().name("realtime-sink".into()).spawn(move || pump(s2, o2)).expect("realtime thread");
        Arc::new(RealtimeSink { s, out })
    }

    fn put(&self, it: Item) {
        self.s.q.lock().unwrap().push_back(it);
        self.s.cv.notify_one();
    }

    pub fn close(&self) {
        self.s.closed.store(true, Ordering::Release);
        self.s.cv.notify_all();
    }

    pub fn set_paused(&self, p: bool) { self.s.paused.store(p, Ordering::Release) }
}

fn pump(s: Arc<Shared>, out: Arc<dyn MediaSink>) {
    let mut t0 = Instant::now();
    let mut first = i64::MIN;
    let mut paused_at: Option<Instant> = None;
    while !s.closed.load(Ordering::Acquire) {
        let item = {
            let mut q = s.q.lock().unwrap();
            loop {
                if s.closed.load(Ordering::Acquire) {
                    return;
                }
                if let Some(it) = q.pop_front() {
                    break it;
                }
                q = s.cv.wait_timeout(q, Duration::from_millis(200)).unwrap().0;
            }
        };
        if let Item::End(e) = item {
            out.on_end(e);
            return;
        }
        if s.rebase.swap(false, Ordering::AcqRel) {
            first = i64::MIN;
        }
        if first == i64::MIN {
            first = item.ts();
            t0 = Instant::now();
        }
        while !s.closed.load(Ordering::Acquire) {
            if s.paused.load(Ordering::Acquire) {
                paused_at.get_or_insert_with(Instant::now);
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }
            if let Some(p) = paused_at.take() {
                t0 += p.elapsed();
            }
            let due = t0 + Duration::from_millis((item.ts() - first).max(0) as u64);
            let now = Instant::now();
            if due <= now {
                break;
            }
            std::thread::sleep((due - now).min(Duration::from_millis(30)));
        }
        if s.closed.load(Ordering::Acquire) {
            return;
        }
        match item {
            Item::V(c, k, t, w, h, d) => out.on_video(c, k, t, w, h, d),
            Item::A(t, d, c) => out.on_audio(t, d, c),
            Item::End(_) => {}
        }
    }
}

impl MediaSink for RealtimeSink {
    fn on_video(&self, codec: VideoCodec, keyframe: bool, timestamp_ms: i64, width: u32, height: u32, data: Vec<u8>) { self.put(Item::V(codec, keyframe, timestamp_ms, width, height, data)) }
    fn on_audio(&self, timestamp_ms: i64, data: Vec<u8>, codec: AudioCodec) { self.put(Item::A(timestamp_ms, data, codec)) }
    fn on_flush(&self) {
        self.s.q.lock().unwrap().clear();
        self.s.rebase.store(true, Ordering::Release);
        self.out.on_flush();
    }
    fn on_end(&self, error: Option<String>) { self.put(Item::End(error)) }
}

/// One handle for both, so whoever closes the stream closes the pacing thread too.
pub struct ClipHandle {
    pub rt: Arc<RealtimeSink>,
    pub inner: Box<dyn StreamHandle>,
}

impl StreamHandle for ClipHandle {
    fn set_audio(&self, on: bool) { self.inner.set_audio(on) }
    fn pause(&self) {
        self.rt.set_paused(true);
        self.inner.pause();
    }
    fn resume(&self) {
        self.rt.set_paused(false);
        self.inner.resume();
    }
    fn close(&self) {
        self.rt.close();
        self.inner.close();
    }
}
