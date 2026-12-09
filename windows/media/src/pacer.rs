//! Maps a stream's timestamps to presentation times on the [`crate::now_ns`] clock, with an adaptive jitter
//! buffer: the Android app's Pacer (itself the web player's FramePlayer scheme).
//!
//! Each frame's lateness is how far behind the earliest-ever mapping it arrived. The buffer delay tracks the
//! 95th percentile of recent lateness (+30 ms), rising fast and decaying slowly, so a clean link runs with
//! ~60 ms of delay and a Wi-Fi hiccup buys more slack only while it's needed. The decay (3% a frame) brings the
//! delay back under 200 ms about 10 s after a 1 s stall; at 1% it lingered 15–20 s, a long time spent behind live.
//!
//! `speed` divides timestamp deltas (24/7 playback at 2x arrives with 2 s of footage per second).
//! Not thread safe: callers hold a lock.

const WARMUP: u32 = 20;
const WINDOW: usize = 120;

pub struct Pacer {
    immediate_first: bool,
    min_jitter_ms: f64,
    base_ns: i64, // presentation(ts) = base_ns + ts / speed + jitter
    has_base: bool,
    anchor_ts: i64,
    speed: f64,
    lateness: [i64; WINDOW],
    late_count: usize,
    late_idx: usize,
    warm_min: i64,
    since_shift: usize,
    seen: u32,
    scratch: [i64; WINDOW],
    jitter_ms: f64,
}

impl Pacer {
    /// `immediate_first`: show the first frame after a start the moment it arrives (pictures); sound gets its
    /// cushion from the start. `min_jitter_ms`: the least buffer delay (sound needs more than pictures).
    pub fn new(immediate_first: bool, min_jitter_ms: f64) -> Pacer {
        Pacer {
            immediate_first,
            min_jitter_ms,
            base_ns: 0,
            has_base: false,
            anchor_ts: 0,
            speed: 1.0,
            lateness: [0; WINDOW],
            late_count: 0,
            late_idx: 0,
            warm_min: 0,
            since_shift: 0,
            seen: 0,
            scratch: [0; WINDOW],
            jitter_ms: 120f64.max(min_jitter_ms),
        }
    }

    /// The picture pacer's settings (first frame at once, 60 ms floor).
    pub fn video() -> Pacer { Pacer::new(true, 60.0) }
    /// The sound pacer's settings (no immediate first, 250 ms floor).
    pub fn sound() -> Pacer { Pacer::new(false, 250.0) }

    pub fn reset(&mut self, speed: f64) {
        self.has_base = false;
        self.speed = speed;
        self.late_count = 0;
        self.late_idx = 0;
        self.seen = 0;
    }

    pub fn jitter_ms(&self) -> f64 { self.jitter_ms }
    pub fn speed(&self) -> f64 { self.speed }

    /// When a timestamp is due, without recording anything; None before the mapping is set.
    pub fn presentation_of(&self, ts_ms: i64) -> Option<i64> {
        if !self.has_base || self.seen < 2 {
            return None;
        }
        Some(self.base_ns + ((ts_ms - self.anchor_ts) as f64 / self.speed * 1e6) as i64 + (self.jitter_ms * 1e6) as i64)
    }

    /// Record a frame's arrival; returns its presentation time.
    pub fn on_arrival(&mut self, ts_ms: i64, arrival_ns: i64) -> i64 {
        if !self.has_base {
            self.has_base = true;
            self.anchor_ts = ts_ms;
            self.base_ns = arrival_ns;
        }
        let media_ns = ((ts_ms - self.anchor_ts) as f64 / self.speed * 1e6) as i64;
        let mut late = arrival_ns - (self.base_ns + media_ns);
        if late < 0 {
            // Arrived earlier than the mapping allows: the mapping was too late; move it.
            self.base_ns += late;
            late = 0;
        }
        // The first picture after a start or seek is shown the moment it's decoded (the stream is already paced
        // upstream, and that picture tells the user the seek worked). The jitter delay applies after it.
        if self.seen == 0 && self.immediate_first {
            self.seen = 1;
            self.warm_min = late;
            return arrival_ns;
        }
        self.seen += 1;
        if self.seen <= WARMUP {
            self.warm_min = if self.seen == 1 { late } else { self.warm_min.min(late) };
            if self.seen == WARMUP && self.warm_min > 0 {
                self.base_ns += self.warm_min; // anchor to the best-case path, not the first frame
            }
            return self.base_ns + media_ns + (self.jitter_ms * 1e6) as i64;
        }
        self.lateness[self.late_idx] = late;
        self.late_idx = (self.late_idx + 1) % WINDOW;
        if self.late_count < WINDOW {
            self.late_count += 1;
        }
        if self.late_count > 10 {
            let n = self.late_count;
            self.scratch[..n].copy_from_slice(&self.lateness[..n]);
            self.scratch[..n].sort_unstable();
            let p95 = self.scratch[((n as f64 * 0.95) as usize).min(n - 1)] as f64 / 1e6;
            let target = (p95 + 30.0).clamp(self.min_jitter_ms, 1500.0);
            self.jitter_ms += (target - self.jitter_ms) * if target > self.jitter_ms { 0.2 } else { 0.03 };
            // Every full window: if even the best frame arrived late, the mapping is stale (a stall or clock
            // drift); move it later so lateness measures jitter again, not a permanent offset.
            self.since_shift += 1;
            if self.since_shift >= WINDOW && n == WINDOW {
                self.since_shift = 0;
                let min = self.scratch[0];
                if min > 0 {
                    self.base_ns += min;
                    for l in &mut self.lateness[..n] {
                        *l -= min;
                    }
                }
            }
        }
        self.base_ns + media_ns + (self.jitter_ms * 1e6) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_stream_settles_low() {
        let mut p = Pacer::video();
        let mut t = 0i64;
        for i in 0..400 {
            let ts = i * 66;
            t = ts * 1_000_000 + if i % 7 == 0 { 20_000_000 } else { 0 };
            p.on_arrival(ts, t);
        }
        assert!(p.jitter_ms() < 120.0 && p.jitter_ms() >= 60.0, "{}", p.jitter_ms());
        let _ = t;
    }
}
