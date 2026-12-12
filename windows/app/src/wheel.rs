//! The mouse wheel, made to scroll the way Windows browsers do (Edge, Chrome, Firefox), not egui's default (a fixed
//! 40 points a notch, ignoring the system setting, eased out over a long exponential tail):
//! - a notch moves Windows' "lines per notch" setting (3 by default) at 100/3 points a line: 100 points, as in Edge
//!   and Chrome. No acceleration, as in the browsers.
//! - each notch glides there over [`GLIDE`], quick at first and easing to a stop. A notch during a glide pushes its
//!   end further on and glides on from where the page is, so spinning faster scrolls faster by itself. A notch the
//!   other way starts afresh from where the page is.
//! - a touchpad (fractions of a notch, many a second) follows the fingers as it comes, unanimated, as in browsers.
//! - Ctrl + wheel (zoom) is left as it was.
//!
//! It works on the raw input, before the pages see it: it takes the line steps out and feeds the glide in as point
//! steps, one each frame. They're sent as a touch-phase scroll (Start, Move…, End) so egui applies them as they come
//! rather than smoothing them again. The pages that zoom with the wheel (timeline, video) divide by
//! [`POINTS_PER_NOTCH`] to keep their own pace.
use std::time::{Duration, Instant};

use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, RawInput, TouchPhase, Vec2};

/// What one notch of a wheel at the default 3 lines a notch scrolls, in points.
pub const POINTS_PER_NOTCH: f32 = 100.0;
/// How long a notch's glide takes.
const GLIDE: Duration = Duration::from_millis(150);

pub struct Wheel {
    /// Points per notch (winit gives a notch as 1.0): the system's lines per notch (read once) × 100/3.
    per_notch: f32,
    glide: Option<Glide>,
    /// A glide just ended: its End goes out next frame (not with its last step, which End would cancel).
    end_next: bool,
}

/// A glide: positions are totals since it began.
struct Glide {
    modifiers: Modifiers,
    /// Where it's going, where the current stretch of it began (and when), and how far has been sent.
    target: Vec2,
    from: Vec2,
    since: Instant,
    sent: Vec2,
}

impl Glide {
    fn at(&self, now: Instant) -> Vec2 {
        let t = (now.duration_since(self.since).as_secs_f32() / GLIDE.as_secs_f32()).min(1.0);
        let ease = 1.0 - (1.0 - t).powi(3); // ease-out cubic
        self.from + (self.target - self.from) * ease
    }
    fn done(&self, now: Instant) -> bool { now.duration_since(self.since) >= GLIDE }
}

impl Default for Wheel {
    fn default() -> Self {
        Self { per_notch: system_lines() * POINTS_PER_NOTCH / 3.0, glide: None, end_next: false }
    }
}

fn wheel_event(phase: TouchPhase, delta: Vec2, modifiers: Modifiers) -> Event {
    Event::MouseWheel { unit: MouseWheelUnit::Point, delta, phase, source: MouseWheelSource::Wheel, modifiers }
}

impl Wheel {
    /// True while a glide is going: the caller keeps drawing frames.
    pub fn filter(&mut self, raw: &mut RawInput) -> bool {
        let now = Instant::now();
        let mut out = Vec::with_capacity(raw.events.len() + 2);
        if std::mem::take(&mut self.end_next) {
            out.push(wheel_event(TouchPhase::End, Vec2::ZERO, Modifiers::default()));
        }
        for e in raw.events.drain(..) {
            let Event::MouseWheel { unit: MouseWheelUnit::Line, delta, modifiers, phase, source } = e else {
                out.push(e);
                continue;
            };
            if modifiers.ctrl || modifiers.command {
                out.push(Event::MouseWheel { unit: MouseWheelUnit::Line, delta, modifiers, phase, source });
                continue;
            }
            let step = delta * self.per_notch;
            if delta.length() < 0.99 {
                // A touchpad, or a free-spinning wheel's fractions: as they come.
                out.push(wheel_event(TouchPhase::Move, step, modifiers));
                continue;
            }
            match &mut self.glide {
                Some(g) if g.modifiers == modifiers && (g.target - g.at(now)).dot(step) >= 0.0 => {
                    // On the way, the same way: further, gliding on from here.
                    g.from = g.at(now);
                    g.target += step;
                    g.since = now;
                }
                _ => {
                    // A new glide (or the other way): any glide going stops where it is. (No End between: in the
                    // same frame it would cancel that last step; the Start that follows begins afresh anyway.)
                    if let Some(g) = self.glide.take() {
                        let rest = g.at(now) - g.sent;
                        out.push(wheel_event(TouchPhase::Move, rest, g.modifiers));
                    }
                    out.push(wheel_event(TouchPhase::Start, Vec2::ZERO, modifiers));
                    self.glide = Some(Glide { modifiers, target: step, from: Vec2::ZERO, since: now, sent: Vec2::ZERO });
                }
            }
        }
        if let Some(g) = &mut self.glide {
            let p = g.at(now);
            let d = p - g.sent;
            g.sent = p;
            if d != Vec2::ZERO {
                out.push(wheel_event(TouchPhase::Move, d, g.modifiers));
            }
            if g.done(now) {
                self.glide = None;
                self.end_next = true;
            }
        }
        raw.events = out;
        self.glide.is_some() || self.end_next
    }
}

/// macOS has no such setting (its wheel speed applies before the app sees a notch): the default 3.
#[cfg(target_os = "macos")]
fn system_lines() -> f32 { 3.0 }

/// Windows' "lines to scroll per notch" (Settings → Mouse), 3 unless set. "One screen at a time" counts as 3.
#[cfg(windows)]
fn system_lines() -> f32 {
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let mut n: u32 = 3;
    let ok = unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, Some(&mut n as *mut u32 as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok();
    if !ok || n == 0 || n > 100 { 3.0 } else { n as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notch(dy: f32) -> Event {
        Event::MouseWheel { unit: MouseWheelUnit::Line, delta: Vec2::new(0.0, dy), phase: TouchPhase::Move, source: MouseWheelSource::Wheel, modifiers: Modifiers::default() }
    }

    /// Runs frames (feeding `events` at the given frames) until the glide is over; returns the points sent.
    fn run(w: &mut Wheel, mut events: Vec<(usize, Event)>) -> f32 {
        let mut total = 0.0;
        for frame in 0..400 {
            let mut raw = RawInput::default();
            raw.events = events.iter().filter(|(f, _)| *f == frame).map(|(_, e)| e.clone()).collect();
            events.retain(|(f, _)| *f != frame);
            let going = w.filter(&mut raw);
            for e in raw.events {
                if let Event::MouseWheel { unit: MouseWheelUnit::Point, delta, phase: TouchPhase::Move, .. } = e {
                    total += delta.y;
                }
            }
            if !going && events.is_empty() {
                return total;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        panic!("the glide never ended");
    }

    #[test]
    fn notches_arrive_in_full() {
        let mut w = Wheel::default();
        let n = w.per_notch;
        // One notch, then three quick ones (one landing mid-glide), all arrive exactly.
        assert!((run(&mut w, vec![(0, notch(-1.0))]) + n).abs() < 0.01);
        assert!((run(&mut w, vec![(0, notch(-1.0)), (3, notch(-1.0)), (6, notch(-1.0))]) + 3.0 * n).abs() < 0.01);
        // Down, then up mid-glide: the up starts from where it had got to and goes a whole notch.
        let t = run(&mut w, vec![(0, notch(-1.0)), (5, notch(1.0))]);
        assert!(t > -n && t < n, "{t}");
    }
}
