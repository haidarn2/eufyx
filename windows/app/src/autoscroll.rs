//! Middle-click scrolling, as in Windows browsers. Click the middle button to drop an anchor, then move the pointer
//! above or below it: the page under the pointer scrolls that way, faster the further away. Any click or Esc stops
//! it (that click does nothing else). Or hold the middle button, move, and let go to stop.
//!
//! It works on the raw input, before the pages see it: the middle button's own events never reach them, and the
//! scrolling arrives as ordinary wheel input, so whatever scroll area is under the pointer scrolls.
use std::time::{Duration, Instant};

use egui::{Color32, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, Stroke, TouchPhase, Vec2};

/// How far (points) the pointer may sit from the anchor before it scrolls.
const DEAD: f32 = 10.0;
/// A press and release quicker than this, without moving, leaves the anchor in place (click mode).
const CLICK: Duration = Duration::from_millis(350);

#[derive(Default)]
pub struct AutoScroll {
    anchor: Option<Pos2>,
    since: Option<Instant>,
    moved: bool,
    pos: Option<Pos2>,
    last: Option<Instant>,
    /// Buttons whose release must not reach the pages (their press stopped the scrolling).
    swallow: Vec<PointerButton>,
}

impl AutoScroll {
    pub fn active(&self) -> bool { self.anchor.is_some() }

    fn stop(&mut self) {
        self.anchor = None;
        self.last = None;
    }

    /// Takes the middle button's events (and the click that stops it) out of `raw`, and adds this frame's scroll.
    /// True while scrolling: the caller keeps drawing frames.
    pub fn filter(&mut self, raw: &mut RawInput) -> bool {
        let now = Instant::now();
        let mut keep = Vec::with_capacity(raw.events.len());
        for e in raw.events.drain(..) {
            match e {
                Event::PointerMoved(p) => {
                    self.pos = Some(p);
                    if self.anchor.is_some_and(|a| (p - a).length() > DEAD) {
                        self.moved = true;
                    }
                    keep.push(e);
                }
                Event::PointerGone => {
                    self.pos = None;
                    keep.push(e);
                }
                Event::PointerButton { pos, button, pressed, .. } => {
                    if !pressed && self.swallow.contains(&button) {
                        self.swallow.retain(|b| *b != button);
                    } else if self.anchor.is_some() {
                        if pressed {
                            // Any press stops it, and goes no further (nor does its release).
                            self.stop();
                            self.swallow.push(button);
                        } else if button == PointerButton::Middle {
                            // The release of the press that started it: a quick click stays anchored.
                            if self.moved || self.since.is_none_or(|t| t.elapsed() > CLICK) {
                                self.stop();
                            }
                        } else {
                            keep.push(e);
                        }
                    } else if button == PointerButton::Middle {
                        if pressed {
                            self.anchor = Some(pos);
                            self.pos = Some(pos);
                            self.since = Some(now);
                            self.moved = false;
                            self.last = Some(now);
                        }
                    } else {
                        keep.push(e);
                    }
                }
                Event::Key { key: Key::Escape, pressed: true, .. } if self.anchor.is_some() => self.stop(),
                e => keep.push(e),
            }
        }
        raw.events = keep;
        if let (Some(a), Some(p)) = (self.anchor, self.pos) {
            let dt = self.last.map(|t| now.duration_since(t).as_secs_f32()).unwrap_or(0.0).min(0.1);
            self.last = Some(now);
            let d = p.y - a.y;
            if d.abs() > DEAD {
                // Points per second: gentle near the anchor, quick far from it.
                let v = ((d.abs() - DEAD) * 9.0).min(7000.0);
                raw.events.push(Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -d.signum() * v * dt),
                    phase: TouchPhase::Move,
                    source: MouseWheelSource::Unknown,
                    modifiers: Modifiers::default(),
                });
            }
        }
        self.anchor.is_some()
    }

    /// The anchor mark (a circle with up and down arrows) and the matching pointer, over everything.
    pub fn paint(&self, ctx: &egui::Context) {
        let Some(a) = self.anchor else { return };
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("autoscroll")));
        p.circle(a, 14.0, Color32::from_black_alpha(0xC0), Stroke::new(1.5, Color32::from_white_alpha(0xE6)));
        p.circle_filled(a, 2.0, Color32::WHITE);
        let tri = |dir: f32| vec![a + Vec2::new(0.0, dir * 10.0), a + Vec2::new(-4.0, dir * 5.5), a + Vec2::new(4.0, dir * 5.5)];
        for dir in [-1.0, 1.0] {
            p.add(egui::Shape::convex_polygon(tri(dir), Color32::WHITE, Stroke::NONE));
        }
        let d = self.pos.map(|q| q.y - a.y).unwrap_or(0.0);
        ctx.set_cursor_icon(if d > DEAD { egui::CursorIcon::ResizeSouth } else if d < -DEAD { egui::CursorIcon::ResizeNorth } else { egui::CursorIcon::AllScroll });
    }
}
