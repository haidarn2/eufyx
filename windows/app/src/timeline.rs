//! One day of a camera's recordings (Android's Timeline.kt), for the mouse: the playhead stays fixed in the centre and
//! the day moves under it. Drag to move through time (it stops where the button is let go: no fling), wheel to zoom (1 min .. 3 days) around the playhead, click a
//! moment to jump to it. Nothing seeks while the button is down: one seek goes out when the timeline comes to rest.
//! While playing, the timeline follows the picture. Today its right end is now, the live edge: coming to rest there
//! (or in the stretch not saved yet, drawn hatched) goes live, and while live the playhead rides the edge.

use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use eufy_core::RecordedEvent;

use crate::player::{pending_message, DaySpan};
use crate::theme::*;
use crate::util::{clock12, DAY};
use crate::widgets::*;

pub const MIN_SPAN: f32 = 60.0;
pub const MAX_SPAN: f32 = 3.0 * 86400.0;
pub const LIVE_RED: Color32 = Color32::from_rgb(0xFF, 0x3B, 0x30);
const SENT_LIVE: i32 = -1_000_000;

pub struct Input<'a> {
    pub ranges: &'a [(i32, i32)],
    pub events: &'a [RecordedEvent],
    /// None for a past day.
    pub now_sec: Option<i32>,
    /// Now with its fraction of a second (where the live edge is drawn).
    pub now_f: Option<f32>,
    pub playhead: Option<i32>,
    pub span: f32,
    pub live: bool,
    pub pending_from: Option<i32>,
    /// Live is on offer: coming to rest at the edge or in the stretch not saved yet goes live.
    pub live_offered: bool,
    pub prev: Option<&'a DaySpan>,
    pub next: Option<&'a DaySpan>,
    pub has_next: bool,
    pub day_key: i64,
    pub prev_label: String,
    pub next_label: String,
    pub scrubbable: bool,
    pub snap_to_events: bool,
}

#[derive(Default)]
pub struct Output {
    pub seek: Option<i32>,
    /// Go live (`true`: it came to rest in the stretch not saved yet).
    pub live: Option<bool>,
    pub span: Option<f32>,
}

pub struct Timeline {
    center: f32,
    touching: bool,
    target: Option<i32>,
    target_at: Instant,
    sent: Option<i32>,
    shown_day: i64,
    anim: Option<(f32, f32, Instant, f32)>,
    riding: bool,
    initialized: bool,
}

impl Default for Timeline {
    fn default() -> Self { Timeline { center: (DAY / 2) as f32, touching: false, target: None, target_at: Instant::now(), sent: None, shown_day: 0, anim: None, riding: false, initialized: false } }
}

impl Timeline {
    fn animate(&mut self, to: f32, ms: f32) { self.anim = Some((self.center, to, Instant::now(), ms)); }

    pub fn show(&mut self, ui: &mut Ui, inp: &Input, height: f32) -> Output {
        let mut out = Output::default();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
        let w = rect.width().max(1.0);
        let span = inp.span;
        if !self.initialized {
            self.initialized = true;
            self.center = inp.playhead.or(inp.now_sec).unwrap_or(DAY / 2) as f32;
            self.shown_day = inp.day_key;
        }
        let max_sec = match inp.now_sec { Some(n) => (n as f32).clamp(0.0, DAY as f32), None if inp.has_next => 2.0 * DAY as f32, None => DAY as f32 };
        let clamp = |v: f32| v.clamp(-(DAY as f32), max_sec);
        // Scrolled into another day and it became the day shown: the same moment, in its seconds.
        if inp.day_key != self.shown_day {
            let d = ((self.shown_day - inp.day_key) * DAY as i64) as f32;
            self.shown_day = inp.day_key;
            let gliding = self.anim.is_some();
            self.anim = None;
            self.center += d;
            self.target = self.target.map(|t| t + d as i32);
            if gliding {
                if let Some(t) = self.target {
                    self.center = t as f32;
                }
            }
            if self.target.is_none() && !self.touching {
                self.center = self.center.clamp(0.0, max_sec.max(1.0));
            }
        }
        let snap_px = 14.0;
        let id = Id::unique("timeline");
        let resp = ui.interact(rect, id, if inp.scrubbable { Sense::click_and_drag() } else { Sense::click() });
        if resp.hovered() {
            ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else if inp.scrubbable { egui::CursorIcon::Grab } else { egui::CursorIcon::PointingHand });
        }
        // Wheel: zoom around the playhead.
        if resp.hovered() {
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y + i.smooth_scroll_delta.x, i.zoom_delta()));
            let f = if zoom != 1.0 { 1.0 / zoom } else if scroll != 0.0 { (-scroll / (5.0 * crate::wheel::POINTS_PER_NOTCH)).exp() } else { 1.0 };
            if f != 1.0 {
                out.span = Some((span * f).clamp(MIN_SPAN, MAX_SPAN));
            }
        }
        let mut send = |me: &mut Timeline, sec: f32| -> Option<i32> {
            if let (Some(n), true) = (inp.now_sec, inp.live_offered) {
                let edge = n as f32 - snap_px / w * span;
                if sec >= edge.min(inp.pending_from.unwrap_or(n) as f32) {
                    me.target = None;
                    if me.sent == Some(SENT_LIVE) {
                        return None;
                    }
                    me.sent = Some(SENT_LIVE);
                    out.live = Some(sec < edge);
                    return None;
                }
            }
            let mut s = (sec.floor() as i32).clamp(-DAY, 2 * DAY - 1);
            if inp.snap_to_events {
                let tol = (snap_px / w * span) as i32;
                if let Some(e) = inp.events.iter().find(|e| s >= e.start_sec - tol && s <= e.end_sec + tol).or_else(|| inp.events.iter().find(|e| e.start_sec > s)) {
                    s = e.start_sec;
                }
            }
            me.target = Some(s);
            me.target_at = Instant::now();
            if me.sent.map(|x| (x - s).abs() <= 1).unwrap_or(false) {
                return Some(s);
            }
            me.sent = Some(s);
            out.seek = Some(s);
            Some(s)
        };
        if inp.scrubbable {
            if resp.drag_started() {
                self.anim = None;
                self.touching = true;
                self.riding = false;
                self.sent = None;
            }
            if resp.dragged() {
                let dx = resp.drag_delta().x;
                self.center = clamp(self.center - dx / w * span);
            }
            if resp.drag_stopped() {
                // No momentum: it rests exactly where it was let go (clips: snapped onto the nearest one).
                self.sent = None;
                let c = self.center;
                let s = send(self, c);
                if let (true, Some(s)) = (inp.snap_to_events, s) {
                    if (s as f32 - c).abs() > 0.5 {
                        self.animate(s as f32, 280.0);
                    }
                }
                self.touching = false;
            }
            if resp.clicked() {
                if let Some(p) = resp.interact_pointer_pos() {
                    self.sent = None;
                    let to = clamp(self.center + (p.x - rect.center().x) / w * span);
                    let s = send(self, to);
                    let end = if inp.snap_to_events { s.map(|v| v as f32).unwrap_or(to) } else { to };
                    self.animate(end, 220.0);
                }
            }
        } else if resp.clicked() {
            // Clips only: a click on an event plays it.
            if let Some(p) = resp.interact_pointer_pos() {
                let sec = self.center + (p.x - rect.center().x) / w * span;
                let tol = snap_px / w * span;
                if let Some(e) = inp.events.iter().filter(|e| sec >= e.start_sec as f32 - tol && sec <= e.end_sec as f32 + tol).min_by(|a, b| {
                    let da = ((a.start_sec + a.end_sec) as f32 / 2.0 - sec).abs();
                    let db = ((b.start_sec + b.end_sec) as f32 / 2.0 - sec).abs();
                    da.total_cmp(&db)
                }) {
                    out.seek = Some(e.start_sec);
                }
            }
        }
        // Follow the picture, unless the timeline is held or a seek hasn't landed yet. Not in the frame a seek was just
        // sent from: the inputs still describe the old stream (e.g. live), and following them would glide back to it
        // before the seek lands.
        let smooth = inp.now_sec.is_some() && w / span > 0.25 && (inp.live || inp.now_sec.map(|n| (n as f32 - self.center).abs() < span * 0.6).unwrap_or(false));
        let just_sent = out.seek.is_some();
        if !self.touching && self.anim.is_none() && !just_sent {
            if let Some(p) = inp.playhead {
                if inp.live {
                    self.target = None;
                    let to = inp.now_f.unwrap_or(p as f32);
                    let d = (to - self.center).abs();
                    if d <= 10.0 && smooth {
                        self.riding = true;
                        self.center = to;
                    } else if d <= 10.0 {
                        self.riding = false;
                        self.center = to;
                    } else if d < span {
                        self.riding = false;
                        self.animate(to, 360.0);
                    } else {
                        self.center = to;
                    }
                } else {
                    self.riding = false;
                    let hold = self.target.map(|t| (p - t).abs() > 6 && self.target_at.elapsed() < Duration::from_secs(10)).unwrap_or(false);
                    if !hold {
                        self.target = None;
                        let to = p as f32;
                        if (to - self.center).abs() > 10.0 {
                            self.center = to;
                        } else if (to - self.center).abs() > 0.01 {
                            self.animate(to, 260.0);
                        }
                    }
                }
            }
        }
        if let Some((from, to, start, ms)) = self.anim {
            let t = (start.elapsed().as_secs_f32() * 1000.0 / ms).min(1.0);
            let e = 1.0 - (1.0 - t) * (1.0 - t);
            self.center = from + (to - from) * e;
            if t >= 1.0 {
                self.anim = None;
            } else {
                ui.ctx().request_repaint();
            }
        }
        if smooth && inp.live {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        self.draw(ui, rect, inp, smooth);
        out
    }

    fn draw(&self, ui: &Ui, rect: Rect, inp: &Input, smooth: bool) {
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let s = inp.span;
        let w = rect.width();
        let a = self.center - s / 2.0;
        let x = |sec: f32| rect.left() + (sec - a) / s * w;
        let band_top = rect.top() + 19.0;
        let band_h = rect.height() - 19.0 - 4.0;
        let band_bottom = band_top + band_h;
        let end_sec = if inp.now_sec.is_none() && inp.has_next { 2 * DAY } else { DAY };
        let day_x0 = rect.left().max(x(-(DAY as f32)));
        let day_x1 = rect.right().min(x(end_sec as f32));
        let this_end = rect.right().min(x(DAY as f32));
        let now_x = inp.now_sec.map(|n| x(if smooth { inp.now_f.unwrap_or(n as f32) } else { n as f32 }));
        if day_x1 > day_x0 {
            p.rect_filled(Rect::from_min_max(Pos2::new(day_x0, band_top), Pos2::new(day_x1, band_bottom)), 8, PANEL2);
        }
        // The three days' ranges and events joined, in this day's seconds.
        fn shift(v: &[(i32, i32)], d: i32) -> impl Iterator<Item = (i32, i32)> + '_ { v.iter().map(move |(a, b)| (a + d, b + d)) }
        let mut ranges: Vec<(i32, i32)> = Vec::new();
        if let Some(pd) = inp.prev {
            ranges.extend(shift(&pd.ranges, -DAY));
        }
        ranges.extend(inp.ranges.iter().copied());
        if let Some(nd) = inp.next {
            ranges.extend(shift(&nd.ranges, DAY));
        }
        for (r0, r1) in ranges {
            let x0 = rect.left().max(x(r0 as f32));
            let x1 = rect.right().min(x(r1 as f32));
            if x1 <= x0 {
                continue;
            }
            p.rect_filled(Rect::from_min_max(Pos2::new(x0, band_top), Pos2::new(x1, band_bottom)), 0, alpha(ACCENT, 0.22));
            p.rect_filled(Rect::from_min_max(Pos2::new(x0, band_bottom - 2.0), Pos2::new(x1, band_bottom)), 0, alpha(ACCENT, 0.85));
        }
        // Later today: hatched.
        if let (Some(n), Some(xn)) = (inp.now_sec, now_x) {
            if n < DAY {
                let xn = xn.max(rect.left());
                if xn < this_end {
                    let hp = p.with_clip_rect(Rect::from_min_max(Pos2::new(xn, band_top), Pos2::new(this_end, band_bottom)).intersect(p.clip_rect()));
                    let mut gx = xn - band_h;
                    while gx < this_end {
                        hp.line_segment([Pos2::new(gx, band_bottom), Pos2::new(gx + band_h, band_top)], Stroke::new(1.0, white(0x22)));
                        gx += 7.0;
                    }
                }
            }
        }
        // Not saved yet: soft accent stripes, labelled where there's room.
        if let (Some(n), Some(pf), Some(xn)) = (inp.now_sec, inp.pending_from, now_x) {
            if pf < n {
                let xp = x(pf as f32).min(xn - 8.0);
                let x0 = rect.left().max(xp);
                let x1 = rect.right().min(xn);
                if x1 > x0 {
                    let r = Rect::from_min_max(Pos2::new(x0, band_top), Pos2::new(x1, band_bottom));
                    p.rect_filled(r, 0, alpha(ACCENT, 0.10));
                    let hp = p.with_clip_rect(r.intersect(p.clip_rect()));
                    // (From the first stripe that can show: zoomed in, the stretch starts far off to the left.)
                    let mut gx = xp - band_h;
                    if gx < x0 - band_h {
                        gx += ((x0 - band_h - gx) / 6.0).floor() * 6.0;
                    }
                    while gx < x1 {
                        hp.line_segment([Pos2::new(gx, band_bottom), Pos2::new(gx + band_h, band_top)], Stroke::new(1.5, alpha(ACCENT, 0.42)));
                        gx += 6.0;
                    }
                    for label in [pending_message(n - pf), "Still being saved".to_string()] {
                        let g = p.layout_no_wrap(label, font(9.5), white(0xE6));
                        if g.size().x + 16.0 <= xn - xp {
                            let lx = ((xp + xn) / 2.0 - g.size().x / 2.0).clamp(x0 + 4.0, (x0 + 4.0).max(x1 - g.size().x - 4.0));
                            let ly = band_top + (band_h - g.size().y) / 2.0;
                            hp.rect_filled(Rect::from_min_size(Pos2::new(lx - 4.0, ly - 1.0), g.size() + Vec2::new(8.0, 2.0)), 4, Color32::from_rgba_unmultiplied(0x10, 0x13, 0x18, 0xB3));
                            hp.galley(Pos2::new(lx, ly), g, Color32::WHITE);
                            break;
                        }
                    }
                }
            }
        }
        // Events.
        let draw_ev = |e: &RecordedEvent, d: i32| {
            let x0 = x((e.start_sec + d) as f32);
            let x1 = (x0 + 3.0).max(x((e.end_sec + d) as f32));
            if x1 < rect.left() || x0 > rect.right() {
                return;
            }
            let c = event_color(e.types.first().map(String::as_str).unwrap_or("motion"));
            p.rect_filled(Rect::from_min_max(Pos2::new(x0, band_top + band_h * 0.22), Pos2::new(x1, band_top + band_h * 0.78)), 2, c);
        };
        if let Some(pd) = inp.prev {
            pd.events.iter().for_each(|e| draw_ev(e, -DAY));
        }
        inp.events.iter().for_each(|e| draw_ev(e, 0));
        if let Some(nd) = inp.next {
            nd.events.iter().for_each(|e| draw_ev(e, DAY));
        }
        // Ticks: labelled majors ≥ 76 px apart, minors down to 9 px. 12-hour labels.
        let steps = [1, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200, 86400];
        let major = *steps.iter().find(|st| **st as f32 / s * w >= 76.0).unwrap_or(&86400);
        let minor = steps.iter().copied().find(|st| *st as f32 / s * w >= 9.0 && major % st == 0).filter(|m| *m < major);
        let lo = (-(DAY as f32)).max(a);
        let hi = (end_sec as f32).min(a + s);
        if let Some(mi) = minor {
            let mut mm = (lo / mi as f32).floor() as i32 * mi;
            while mm as f32 <= hi {
                if mm.rem_euclid(major) != 0 {
                    let mx = x(mm as f32);
                    let half = mm.rem_euclid(mi * 5) == 0 && mi * 5 < major;
                    p.line_segment([Pos2::new(mx, band_top - if half { 3.0 } else { 2.0 }), Pos2::new(mx, band_top + band_h * if half { 0.28 } else { 0.16 })], Stroke::new(1.0, white(if half { 0x40 } else { 0x24 })));
                }
                mm += mi;
            }
        }
        let mut t = (lo / major as f32).floor() as i32 * major;
        while t as f32 <= hi {
            let tx = x(t as f32);
            if tx >= rect.left() {
                p.line_segment([Pos2::new(tx, band_top - 5.0), Pos2::new(tx, band_top + band_h * 0.4)], Stroke::new(1.0, white(0x55)));
                let tt = t.rem_euclid(DAY);
                let label = if major < 60 { clock12(tt, true) } else if major < 3600 { clock12(tt, false) } else { clock12(tt, false).replace(":00 ", " ") };
                p.text(Pos2::new(tx, rect.top() + 2.0), Align2::CENTER_TOP, label, font(10.0), MUTED);
            }
            t += major;
        }
        // Midnight between days, with the days' names.
        for (mid, before, after) in [(0, inp.prev_label.as_str(), ""), (DAY, "", if inp.has_next { inp.next_label.as_str() } else { "" })] {
            let mx = x(mid as f32);
            if mx < rect.left() - 80.0 || mx > rect.right() + 80.0 || (mid == DAY && end_sec == DAY) {
                continue;
            }
            p.line_segment([Pos2::new(mx, band_top - 2.0), Pos2::new(mx, band_bottom)], Stroke::new(1.5, white(0x99)));
            if !before.is_empty() {
                p.text(Pos2::new(mx - 5.0, band_bottom - 3.0), Align2::RIGHT_BOTTOM, before, bold(10.0), white(0xE6));
            }
            if !after.is_empty() {
                p.text(Pos2::new(mx + 5.0, band_bottom - 3.0), Align2::LEFT_BOTTOM, after, bold(10.0), white(0xE6));
            }
        }
        // The live edge: a red line with a dot on top.
        if let (Some(xn), true) = (now_x, inp.live_offered) {
            if xn >= rect.left() - 4.0 && xn <= rect.right() + 4.0 {
                p.line_segment([Pos2::new(xn, band_top), Pos2::new(xn, band_bottom)], Stroke::new(2.0, alpha(LIVE_RED, 0.9)));
                p.circle_filled(Pos2::new(xn, band_top - 1.0), 3.5, LIVE_RED);
            }
        }
        // The fixed playhead (red while live).
        let px = rect.center().x;
        p.line_segment([Pos2::new(px, band_top - 6.0), Pos2::new(px, rect.bottom())], Stroke::new(2.0, if inp.live { LIVE_RED } else { Color32::WHITE }));
        // While held: what's under the playhead.
        if self.touching {
            let edge = inp.now_sec.filter(|_| inp.live_offered).map(|n| n as f32 - 14.0 / w * s);
            let at_live = edge.map(|e| self.center >= e).unwrap_or(false);
            let in_pending = !at_live && inp.now_sec.is_some() && inp.pending_from.map(|pf| self.center >= pf as f32).unwrap_or(false);
            let label = if at_live { "LIVE".to_string() } else if in_pending { "Still being saved".to_string() } else { clock12((self.center.floor() as i32).rem_euclid(DAY), s <= 1800.0) };
            let g = p.layout_no_wrap(label, bold(11.5), if at_live { Color32::WHITE } else { Color32::from_rgb(0x11, 0x11, 0x11) });
            let bw = g.size().x + 12.0;
            let bh = g.size().y + 4.0;
            let bx = (px - bw / 2.0).clamp(rect.left(), (rect.right() - bw).max(rect.left()));
            p.rect_filled(Rect::from_min_size(Pos2::new(bx, rect.top()), Vec2::new(bw, bh)), bh / 2.0, if at_live { LIVE_RED } else { Color32::WHITE });
            p.galley(Pos2::new(bx + 6.0, rect.top() + 2.0), g, Color32::WHITE);
        }
    }
}
