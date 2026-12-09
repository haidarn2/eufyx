//! A frame-rate log for checking smoothness: set `EUFYX_FPS_LOG` to a file path and, every second that drew frames,
//! a line goes there: frames drawn, the slowest gap between two, and the slowest of each part of a frame (ms):
//! before it (the event loop, between one frame's end and the next's start), building it, waiting for the display,
//! and drawing + presenting it.
//!
//! With `EUFYX_FPS_TEST` set too (seconds, e.g. 6), the app draws frames back to back for that long, from 3 s after
//! it starts, with no input needed: a pure test of how evenly frames reach the screen.
use std::io::Write;
use std::time::Instant;

/// When each part of a frame ended.
pub struct Marks {
    pub start: Instant,
    pub built: Instant,
    pub waited: Instant,
    pub end: Instant,
}

pub struct FpsLog {
    file: std::fs::File,
    since: Instant,
    last: Option<Instant>,
    frames: u32,
    worst: [f32; 5],
}

fn ms(a: Instant, b: Instant) -> f32 { b.duration_since(a).as_secs_f32() * 1000.0 }

impl FpsLog {
    pub fn from_env() -> Option<Self> {
        let path = std::env::var_os("EUFYX_FPS_LOG")?;
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        Some(Self { file, since: Instant::now(), last: None, frames: 0, worst: [0.0; 5] })
    }

    pub fn note(&mut self, s: &str) {
        let _ = writeln!(self.file, "--- {s}");
    }

    pub fn frame(&mut self, m: Marks) {
        // A gap after idle (nothing to draw) isn't a dropped frame: only gaps under 100 ms count.
        let gap = self.last.map(|t| ms(t, m.end)).filter(|g| *g < 100.0).unwrap_or(0.0);
        let before = self.last.map(|t| ms(t, m.start)).filter(|_| gap > 0.0).unwrap_or(0.0);
        let parts = [gap, before, ms(m.start, m.built), ms(m.built, m.waited), ms(m.waited, m.end)];
        for (w, v) in self.worst.iter_mut().zip(parts) {
            *w = w.max(v);
        }
        self.last = Some(m.end);
        self.frames += 1;
        if ms(self.since, m.end) >= 1000.0 {
            let [g, b, w, d, p] = self.worst;
            let _ = writeln!(self.file, "{} frames/s | slowest: gap {g:.1}, before {b:.1}, build {w:.1}, wait {d:.1}, draw+present {p:.1} ms", self.frames);
            self.since = m.end;
            self.frames = 0;
            self.worst = [0.0; 5];
        }
    }
}

/// The test's start and end, if `EUFYX_FPS_TEST` asks for one (and the log is on).
pub fn test_window() -> Option<(Instant, Instant)> {
    std::env::var_os("EUFYX_FPS_LOG")?;
    let secs: f32 = std::env::var("EUFYX_FPS_TEST").ok()?.trim().parse().ok().filter(|s: &f32| *s > 0.0 && *s <= 60.0)?;
    let start = Instant::now() + std::time::Duration::from_secs(3);
    Some((start, start + std::time::Duration::from_secs_f32(secs)))
}
