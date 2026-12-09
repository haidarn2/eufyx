//! The player screen (Android's PlayerScreen.kt): the picture fills the window; over it the header (back, name,
//! connection badge, Events, the menu), the strip at the foot (clock, day, transport, LIVE / "behind · Go live", the
//! timeline), the PTZ pad and zoom, the aim crosshair, the stats panel. A camera without 24/7 gets its day's clips
//! as a list (under the picture, or beside it in a wide window).

use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use eufy_core::{PtzOp, RecordedEvent};
use eufy_media::{Phase, PlayerState};

use crate::app::{Media, Nav};
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::player::Controller;
use crate::theme::*;
use crate::timeline::{self, Timeline, LIVE_RED};
use crate::util::{self, clock12, day_label, now_ms, plural, DAY};
use crate::video::{self, VideoView};
use crate::widgets::*;

const NV_OPTIONS: [(&str, &str); 3] = [("1", "Infrared"), ("2", "Spotlight"), ("0", "Off")];

/// "Full HD (1080p)" → "1080p", "4K Ultra" → "4K", "2K HD" → "2K", "Medium" → "Med": eufy's labels, menu-sized.
fn short_resolution(label: &str) -> &str {
    if label.starts_with("Full HD") { "1080p" } else if label.starts_with("4K") { "4K" } else if label.starts_with("2K") { "2K" } else if label == "Medium" { "Med" } else { label }
}
const CROSSHAIRS: [(&str, &str); 5] = [("RING", "Ring"), ("BRACKETS", "Brackets"), ("CROSS", "Cross"), ("RETICLE", "Scope"), ("OFF", "Off")];

struct Stats {
    rate: [f32; 120],
    buffer: [f32; 120],
    fps: [f32; 120],
    audio: [f32; 120],
    count: usize,
    window: std::collections::VecDeque<(Instant, u64)>,
    kbps: f32,
    link: Option<eufy_core::LinkStats>,
    next: Instant,
}

impl Default for Stats {
    fn default() -> Self { Stats { rate: [0.0; 120], buffer: [0.0; 120], fps: [0.0; 120], audio: [0.0; 120], count: 0, window: Default::default(), kbps: 0.0, link: None, next: Instant::now() } }
}

/// The timeline's usual height, and how much taller it gets where that covers none of the picture.
const TIMELINE_H: f32 = 62.0;
const TIMELINE_EXTRA: f32 = 30.0;

pub struct PlayerScreen {
    pub ctl: Controller,
    view: VideoView,
    timeline: Timeline,
    stats: Option<Stats>,
    menu: Option<u64>,
    ptz_open: bool,
    aim: Vec2,
    aim_drag: bool,
    aim_pulse: Option<Instant>,
    skip: Option<(i32, Instant)>,
    skip_shown: Option<(i32, Instant)>,
    escape_used: bool,
    /// Full screen: the window fills the screen and only the picture is drawn (F or the header's button; F or Esc
    /// leaves). The pointer moving shows a way out for a moment.
    video_only: bool,
    video_only_moved: Option<Instant>,
    preset_press: Option<(i32, Instant)>,
    /// Snapshot, live recording, clip saving.
    capture: crate::capture::Capture,
    /// The pad's "more" panel, and the open pad's rect (it opens above it).
    more: crate::ptz_more::PtzMore,
    pad_rect: Option<Rect>,
    /// Tests: `EUFYX_SELFTEST=capture`: once live plays, a snapshot, then a 6 s recording (local files only);
    /// `ptzmore`: the pad and its "more" panel open (reads only: the preset list and pictures); `lens`: the S4's live
    /// lenses in turn (wide, PTZ, both PiPs, both), 8 s each.
    selftest: Option<(u8, Instant)>,
}

impl PlayerScreen {
    pub fn new(m: &mut Model, media: &Media, sn: &str, tab: &str, event: Option<RecordedEvent>, at: Option<i64>) -> PlayerScreen {
        let mut ctl = Controller::new(m, media, sn);
        let view = VideoView::new(ctl.player.clone(), media.renderer.clone());
        ctl.open(m, tab, event, at);
        let name = m.device(sn).map(|d| d.name.clone()).unwrap_or_else(|| sn.to_string());
        let capture = crate::capture::Capture::new(&m.ctx, media.gpu.clone(), m.backend.clone(), sn, &name);
        let more = crate::ptz_more::PtzMore::new(m, sn);
        PlayerScreen { ctl, view, timeline: Timeline::default(), stats: None, menu: None, ptz_open: false, aim: Vec2::new(0.5, 0.5), aim_drag: false, aim_pulse: None, skip: None, skip_shown: None, escape_used: false, video_only: false, video_only_moved: None, preset_press: None, capture, more, pad_rect: None, selftest: match std::env::var("EUFYX_SELFTEST").ok().as_deref() { Some("capture") => Some((0, Instant::now())), Some("ptzmore") => Some((10, Instant::now())), Some("lens") => Some((20, Instant::now())), Some("presets") => Some((30, Instant::now())), Some("seek") => Some((40, Instant::now())), _ => None } }
    }

    /// Esc closed something in the player this frame (it shouldn't also go back).
    pub fn consumed_escape(&self) -> bool { self.escape_used }

    /// Into or out of full screen (the window follows: see [`crate::app::want_fullscreen`]).
    fn set_video_only(&mut self, ctx: &egui::Context, on: bool) {
        self.video_only = on;
        self.video_only_moved = None;
        self.menu = None;
        crate::app::want_fullscreen(ctx, on);
    }

    /// Full screen: the picture alone, filling the window. F or Esc (or the button that shows while the pointer
    /// moves) goes back; zoom and pan still work.
    fn show_video_only(&mut self, ui: &mut Ui, st: &PlayerState, full: Rect) {
        self.view.show(ui, full, st.width, st.height, &self.ctl.lens, true);
        let (esc, fkey, moved) = ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::F) && !i.modifiers.any(), i.pointer.delta() != Vec2::ZERO));
        if moved {
            self.video_only_moved = Some(Instant::now());
        }
        let shown = self.video_only_moved.is_some_and(|t| t.elapsed() < Duration::from_millis(2500));
        let mut leave = (esc || fkey) && !ui.ctx().egui_wants_keyboard_input();
        if esc {
            self.escape_used = true;
        }
        if shown {
            let c = Pos2::new(full.right() - 32.0, full.top() + 32.0);
            leave |= glass_button(ui, c, 40.0, Icon::Collapse, 18.0, Id::unique("pl-full-exit")).on_hover_text("Leave full screen (F or Esc)").clicked();
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        } else {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
        if leave {
            self.set_video_only(ui.ctx(), false);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model) -> Option<Nav> {
        self.escape_used = false;
        let mut nav = None;
        if let Some(next) = self.ctl.tick(m) {
            ui.ctx().request_repaint_after(next.saturating_duration_since(Instant::now()));
        }
        for slot in self.ctl.take_saved_presets() {
            self.more.saved(slot);
        }
        let st = self.ctl.state();
        for note in self.capture.tick(&self.ctl.player, self.ctl.tab == "live") {
            match note {
                crate::capture::Note::Hint(s) => self.ctl.show_hint(s),
                crate::capture::Note::Message(s) => self.ctl.message = Some(s),
            }
        }
        // A PTZ camera playing live: its presets and their pictures are read now (after the picture, so live isn't
        // slowed), so the pad has them when it opens; the first time, with none saved yet, they take a few seconds.
        if self.ctl.tab == "live" && st.phase == Phase::Playing && st.width > 0 && self.ctl.has_ptz() {
            self.more.load_pad();
        }
        let now = now_ms();
        if let Some((step, at)) = self.selftest {
            let due = |s: u64| at.elapsed() >= Duration::from_secs(s);
            match step {
                0 if st.phase == Phase::Playing && st.width > 0 && due(3) => {
                    self.capture.snapshot(&self.ctl.player, &self.ctl.lens);
                    self.selftest = Some((1, Instant::now()));
                }
                1 if due(2) => {
                    self.toggle_recording();
                    self.selftest = Some((2, Instant::now()));
                }
                2 if due(8) => {
                    self.toggle_recording();
                    self.selftest = None;
                }
                // `presets`: the pad opens at once (as a quick click would), its pictures timed in the log.
                30 if self.ctl.has_ptz() => {
                    m.log("[selftest] presets: pad open");
                    self.ptz_open = true;
                    self.selftest = None;
                }
                10 if st.phase == Phase::Playing && due(3) && self.ctl.has_ptz() => {
                    self.ptz_open = true;
                    self.more.toggle();
                    self.selftest = None;
                }
                // lens: every 8 s of live picture, the next S4 lens (each a make-before-break restart), ending on both.
                20..=24 if st.phase == Phase::Playing && st.width > 0 && !st.handing_over && due(8) => {
                    let lens = ["wide", "ptz", "pip", "pipptz", "both"][(step - 20) as usize];
                    m.log(&format!("[selftest] lens {lens} (on screen {}x{})", st.width, st.height));
                    self.ctl.choose_lens(m, lens);
                    self.selftest = if step < 24 { Some((step + 1, Instant::now())) } else { Some((25, Instant::now())) };
                }
                // `seek`: today's 24/7, jumped around as scrubbing does (some jumps quickly after another), each result
                // logged. Reads only.
                40..=55 if (step == 40 && st.phase == Phase::Playing && st.width > 0 && due(3)) || (step > 40 && at.elapsed() >= Duration::from_millis(if step % 3 == 0 { 600 } else { 6000 })) => {
                    let back = [7200, 3600, 600, 10800, 1800, 300, 5400, 900, 2400, 8000, 4000, 1200, 6600, 450, 9000, 3000][(step - 40) as usize];
                    let sec = self.ctl.now_sec(now) - back;
                    m.log(&format!("[selftest] seek {} to {} (before: {:?} {:?}, msg {:?})", step - 40, back, st.phase, st.error, self.ctl.message));
                    self.ctl.tap(sec);
                    self.selftest = Some((step + 1, Instant::now()));
                }
                56 if due(20) => {
                    m.log(&format!("[selftest] seek done: {:?} {:?}, msg {:?}", st.phase, st.error, self.ctl.message));
                    self.selftest = None;
                }
                25 if st.phase == Phase::Playing && !st.handing_over && due(8) => {
                    m.log(&format!("[selftest] lens done (on screen {}x{})", st.width, st.height));
                    self.selftest = None;
                }
                _ => {}
            }
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        // The clock ticks each second.
        ui.ctx().request_repaint_after(Duration::from_millis((1000 - now % 1000) as u64 + 5));
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, Color32::BLACK);
        if self.video_only {
            self.show_video_only(ui, &st, full);
            return None;
        }
        let live = self.ctl.tab == "live";
        let side_open = m.settings.side_open();
        let list = !self.ctl.timeline_view() && side_open;
        let header_h = 64.0;
        let narrow = full.width() < 560.0;
        let tiny = full.width() < 420.0;
        let shown_h = if video::stacked(st.width, st.height) && video::stacked_view(&self.ctl.lens) != "both" { st.height as f32 / 2.0 } else { st.height as f32 };
        let aspect = if st.width > 0 && st.height > 0 { (shown_h / st.width as f32).clamp(0.4, 1.2) } else { 9.0 / 16.0 };
        let min_panel = 300.0;
        let below = list && full.height() - header_h - full.width() * (9.0 / 16.0) >= min_panel;
        let side = list && !below && full.width() >= 1000.0;
        // A 24/7 camera: its day's events beside the picture in a wide window (the strip stays over the picture).
        let tl_side = self.ctl.timeline_view() && side_open && full.width() >= 1000.0 && full.height() >= 400.0;
        // Room for the list, closed: the header's button opens it.
        let can_side = full.width() >= 1000.0 || (!self.ctl.timeline_view() && full.height() - header_h - full.width() * (9.0 / 16.0) >= min_panel);
        let video_h = (full.width() * aspect).min(full.height() - header_h - min_panel);
        let main = if side || tl_side { Rect::from_min_max(full.min, Pos2::new(full.right() - 360.0, full.bottom())) } else { full };
        let video_rect = if below { Rect::from_min_size(Pos2::new(full.left(), full.top() + header_h), Vec2::new(full.width(), video_h)) } else { main };

        // Keyboard.
        self.keys(ui, m, &st);

        // The picture.
        // Aiming needs the wide lens on screen: the stacked picture's top (or one-lens crop), the wide lens sent alone,
        // or the wide-main picture-in-picture (outside its PTZ inset).
        // (Go-anywhere is the S4's: its aim table is measured on it.)
        let can_aim = live && self.ctl.dual_lens() && self.ctl.has_ptz() && video::wide_region(st.width, st.height, &self.ctl.lens).is_some() && self.ctl.crosshair != "OFF";
        let vo = self.view.show(ui, video_rect, st.width, st.height, &self.ctl.lens, true);
        let hole = vo.wide_hole;
        let can_skip = !live && self.ctl.mode == Some("cont");
        if vo.response.double_clicked() && can_skip {
            if let Some(p) = vo.response.interact_pointer_pos() {
                let dir = if p.x < video_rect.center().x { -1 } else { 1 };
                let total = match self.skip { Some((t, _)) if t.signum() == dir => t + 10 * dir, _ => 10 * dir };
                self.skip = Some((total, Instant::now()));
                self.skip_shown = Some((total, Instant::now()));
            }
        } else if vo.response.clicked() && !self.view.zoomed() {
            // Live on a PTZ camera: a click on the wide lens puts the crosshair there and aims.
            if let (true, Some(w), Some(p)) = (can_aim, vo.wide, vo.response.interact_pointer_pos()) {
                if w.contains(p) && !hole.is_some_and(|h| h.contains(p)) {
                    self.aim = Vec2::new((p.x - w.left()) / w.width(), (p.y - w.top()) / w.height());
                    self.ctl.aim_at(self.aim.x, self.aim.y);
                    self.aim_pulse = Some(Instant::now());
                }
            }
        }
        // Skips add up while clicks keep coming; one seek once they stop.
        if let Some((t, at)) = self.skip {
            if at.elapsed() > Duration::from_millis(650) {
                self.skip = None;
                self.ctl.skip(t);
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some((t, at)) = self.skip_shown {
            let age = at.elapsed().as_secs_f32();
            if age > 1.0 {
                self.skip_shown = None;
            } else {
                let a = (1.0 - (age - 0.6).max(0.0) / 0.4).clamp(0.0, 1.0);
                let c = if t < 0 { Pos2::new(video_rect.left() + video_rect.width() * 0.2, video_rect.center().y) } else { Pos2::new(video_rect.right() - video_rect.width() * 0.2, video_rect.center().y) };
                ui.painter().circle_filled(c, 70.0, white((26.0 * a) as u8));
                icons::paint_at(ui.painter(), if t < 0 { Icon::Left } else { Icon::Right }, c - Vec2::new(0.0, 10.0), 22.0, alpha(Color32::WHITE, a));
                text(ui, c + Vec2::new(0.0, 16.0), Align2::CENTER_CENTER, format!("{} seconds", t.abs()), bold(12.0), alpha(Color32::WHITE, a));
                ui.ctx().request_repaint();
            }
        }
        if can_aim {
            if let Some(w) = vo.wide {
                self.crosshair(ui, w, hole);
            }
        }
        self.status_overlay(ui, &st, video_rect);

        // The strip (over the picture, or atop the clip panel).
        let mut strip_h = 0.0;
        if below || side {
            let panel = if below { Rect::from_min_max(Pos2::new(full.left(), video_rect.bottom()), full.max) } else { Rect::from_min_max(Pos2::new(main.right(), full.top()), full.max) };
            ui.painter().rect_filled(panel, 0, BG);
            let top = if side { panel.top() + 12.0 } else { panel.top() + 8.0 };
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(Pos2::new(panel.left() + 8.0, top), Pos2::new(panel.right() - 8.0, panel.bottom()))));
            // (In a panel the timeline covers nothing: it gets its full thickness.)
            self.strip(&mut c, m, &st, now, !narrow && below, true, TIMELINE_H + TIMELINE_EXTRA);
            let used = c.min_rect().bottom() + 4.0;
            ui.painter().rect_filled(Rect::from_min_size(Pos2::new(panel.left(), used), Vec2::new(panel.width(), 1.0)), 0, LINE);
            let (list_bottom, all) = see_all_foot(ui, panel);
            if all {
                nav = Some(Nav::Events { sn: self.ctl.sn.clone(), day: self.ctl.day });
            }
            let list_rect = Rect::from_min_max(Pos2::new(panel.left(), used + 1.0), Pos2::new(panel.right(), list_bottom));
            let mut lc = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
            lc.set_clip_rect(list_rect);
            let current = self.ctl.clip.as_ref().map(|c| c.id.clone());
            self.clip_list(&mut lc, m, current, false);
            if self.ctl.hint.is_some() {
                hint_pill(ui, self.ctl.hint.as_deref().unwrap(), Pos2::new(video_rect.center().x, video_rect.bottom() - 24.0));
            }
        } else {
            // Measure: the strip grows upwards from the foot.
            let inline = !narrow;
            let rows = 36.0 + if !live && !inline { 48.0 } else { 0.0 } + TIMELINE_H + 28.0 + if self.ctl.hint.is_some() { 36.0 } else { 0.0 };
            // Over the picture: thicker only into the empty band under a letterboxed picture, never over the video.
            let spare = (main.bottom() - vo.picture.bottom()).max(0.0);
            let extra = (spare - rows).clamp(0.0, TIMELINE_EXTRA);
            let rows = rows + extra;
            let r = Rect::from_min_max(Pos2::new(main.left(), main.bottom() - rows), main.max);
            vgradient(ui, r, Color32::TRANSPARENT, black(0xC0));
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(Pos2::new(r.left() + 8.0, r.top() + 18.0), Pos2::new(r.right() - 8.0, r.bottom() - 10.0))));
            self.strip(&mut c, m, &st, now, inline, false, TIMELINE_H + extra);
            strip_h = rows;
        }
        if tl_side {
            let panel = Rect::from_min_max(Pos2::new(main.right(), full.top()), full.max);
            ui.painter().rect_filled(panel, 0, BG);
            ui.painter().rect_filled(Rect::from_min_size(panel.min, Vec2::new(1.0, panel.height())), 0, LINE);
            let head = Rect::from_min_size(panel.min, Vec2::new(panel.width(), 48.0));
            let n = self.ctl.events.len();
            let title = format!("Events · {}{}", day_label(self.ctl.day), if n > 0 { format!(" · {n}") } else { String::new() });
            text_clipped(ui, Pos2::new(head.left() + 16.0, head.center().y), Align2::LEFT_CENTER, &title, bold(12.5), MUTED, head.width() - 64.0);
            if icon_button(ui, Pos2::new(head.right() - 24.0, head.center().y), 32.0, Icon::Close, 14.0, MUTED, Id::unique("pl-side-close"), true).on_hover_text("Hide the list (E)").clicked() {
                m.settings.set_side_open(false);
            }
            let (list_bottom, all) = see_all_foot(ui, Rect::from_min_max(Pos2::new(panel.left() + 1.0, panel.top()), panel.max));
            if all {
                nav = Some(Nav::Events { sn: self.ctl.sn.clone(), day: self.ctl.day });
            }
            let list_rect = Rect::from_min_max(Pos2::new(panel.left() + 1.0, head.bottom()), Pos2::new(panel.right(), list_bottom));
            let mut lc = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
            lc.set_clip_rect(list_rect);
            let current = self.current_event(&st).map(|e| e.id);
            self.clip_list(&mut lc, m, current, true);
        }

        // The header.
        let hr = Rect::from_min_size(Pos2::new(main.left() + 6.0, full.top() + 6.0), Vec2::new(main.width() - 12.0, 52.0));
        let name = self.ctl.device.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| self.ctl.sn.clone());
        // One see-through pill in two halves: back + the camera's name (click: back), then how it's reached (click:
        // the connection details), filled with its colour and parted from the name by a line of it.
        let route_w = self.ctl.route.as_deref().map(|r| route_half_width(ui, r, tiny)).unwrap_or(0.0);
        let picture = st.width > 0 && self.ctl.pending.is_none();
        let cap_w = if picture { if live { 92.0 } else { 46.0 } } else { 0.0 };
        let name_w = text_width(ui, &name, bold(16.0)).min(hr.width() - 246.0 - route_w - cap_w).max(40.0);
        let left_w = 38.0 + name_w + if self.ctl.route.is_some() { 12.0 } else { 14.0 };
        let pill = Rect::from_min_size(Pos2::new(hr.left(), hr.center().y - 20.0), Vec2::new(left_w + route_w, 40.0));
        let left = Rect::from_min_size(pill.min, Vec2::new(left_w, 40.0));
        let ends = |l: bool, r: bool| egui::CornerRadius { nw: if l { 20 } else { 0 }, sw: if l { 20 } else { 0 }, ne: if r { 20 } else { 0 }, se: if r { 20 } else { 0 } };
        ui.painter().rect_filled(pill, 20, black(0x59));
        let back = click(ui, left, Id::unique("pl-back")).on_hover_text("Back (Esc)");
        ui.painter().rect_filled(left, ends(true, route_w == 0.0), hover_tint(&back));
        icons::paint_at(ui.painter(), Icon::Back, Pos2::new(pill.left() + 20.0, pill.center().y), 20.0, Color32::WHITE);
        if back.clicked() {
            nav = Some(Nav::Back);
        }
        text_clipped(ui, Pos2::new(pill.left() + 38.0, pill.center().y), Align2::LEFT_CENTER, &name, bold(16.0), Color32::WHITE, name_w);
        if let Some(route) = self.ctl.route.clone() {
            let rr = Rect::from_min_max(Pos2::new(left.right(), pill.top()), pill.max);
            if route_half(ui, rr, ends(false, true), &route, tiny).on_hover_text("Connection details").clicked() {
                self.stats = if self.stats.is_some() { None } else { Some(Stats::default()) };
            }
        }
        ui.painter().rect_stroke(pill, 20, Stroke::new(1.0, white(0x33)), StrokeKind::Inside);
        // Events (this camera, this day) and the menu.
        let menu_c = Pos2::new(hr.right() - 20.0, hr.center().y);
        let menu_r = glass_button(ui, menu_c, 40.0, Icon::Settings, 0.0, Id::unique("pl-menu")).on_hover_text("Options");
        for k in -1..=1 {
            ui.painter().circle_filled(menu_c + Vec2::new(0.0, k as f32 * 7.0), 2.0, TEXT);
        }
        if menu_r.clicked() {
            self.menu = if self.menu.is_some() { None } else { Some(ui.ctx().cumulative_pass_nr()) };
            if self.menu.is_some() && self.ctl.tab == "live" { self.ctl.load_resolution(); }
        }
        // Events: opens and closes this day's list beside (or under) the picture, lit while it shows; the list's
        // "See all events" goes to the Events page. A window with no room for the list: straight to the page.
        let ev_label = "Events";
        let ew = if tiny { 38.0 } else { text_width(ui, ev_label, bold(13.0)) + 46.0 };
        // Full screen: only the picture.
        let full_c = Pos2::new(menu_c.x - 46.0, hr.center().y);
        if glass_button(ui, full_c, 40.0, Icon::Expand, 18.0, Id::unique("pl-full")).on_hover_text("Full screen, just the picture (F)").clicked() {
            self.set_video_only(ui.ctx(), true);
        }
        let er = Rect::from_min_size(Pos2::new(full_c.x - 26.0 - ew, hr.center().y - 17.0), Vec2::new(ew, 34.0));
        let list_shown = below || side || tl_side;
        // (A 24/7 camera's list also needs the height.)
        let can_side = can_side && (!self.ctl.timeline_view() || full.height() >= 400.0);
        let tip = if !can_side { "This camera's events" } else if list_shown { "Hide the events list (E)" } else { "Show the events list (E)" };
        let eresp = click(ui, er, Id::unique("pl-events")).on_hover_text(tip);
        let (fill, edge, ink) = if list_shown {
            (alpha(ACCENT, if eresp.hovered() { 0.45 } else { 0.32 }), alpha(ACCENT, 0.8), Color32::WHITE)
        } else {
            (if eresp.hovered() { black(0x80) } else { black(0x59) }, white(0x33), white(0xD9))
        };
        ui.painter().rect_filled(er, 12, fill);
        ui.painter().rect_stroke(er, 12, Stroke::new(1.0, edge), StrokeKind::Inside);
        icons::paint_at(ui.painter(), Icon::Bell, Pos2::new(er.left() + 19.0, er.center().y), 16.0, ink);
        if !tiny {
            text(ui, Pos2::new(er.left() + 33.0, er.center().y), Align2::LEFT_CENTER, ev_label, bold(13.0), ink);
        }
        if eresp.clicked() {
            if can_side {
                m.settings.set_side_open(!list_shown);
            } else {
                nav = Some(Nav::Events { sn: self.ctl.sn.clone(), day: self.ctl.day });
            }
        }
        // Snapshot, and recording live.
        if picture {
            let y = hr.center().y;
            let snap_c = Pos2::new(er.left() - 26.0, y);
            if glass_button(ui, snap_c, 40.0, Icon::Camera, 18.0, Id::unique("pl-snap")).on_hover_text("Save a snapshot (Pictures\\eufyX)").clicked() {
                self.capture.snapshot(&self.ctl.player, &self.ctl.lens);
            }
            if live {
                let rec_c = Pos2::new(snap_c.x - 46.0, y);
                let recording = self.capture.recording().is_some();
                let tip = if recording { "Stop recording" } else { "Record live (Videos\\eufyX)" };
                if glass_button(ui, rec_c, 40.0, Icon::Record, 0.0, Id::unique("pl-rec")).on_hover_text(tip).clicked() {
                    self.toggle_recording();
                }
                if recording {
                    ui.painter().rect_filled(Rect::from_center_size(rec_c, Vec2::splat(12.0)), 2, LIVE_RED);
                } else {
                    icons::paint_at(ui.painter(), Icon::Record, rec_c, 18.0, LIVE_RED);
                }
            }
        }
        // While recording: a red "REC m:ss" under the header.
        if let Some(stored) = self.capture.recording() {
            let label = match stored { Some(ms) => format!("REC {}:{:02}", ms / 60_000, ms / 1000 % 60), None => "REC".to_string() };
            let w = text_width(ui, &label, bold(13.0)) + 34.0;
            let r = Rect::from_min_size(Pos2::new(main.left() + 12.0, full.top() + 66.0), Vec2::new(w, 26.0));
            ui.painter().rect_filled(r, 13, black(0x99));
            ui.painter().circle_filled(Pos2::new(r.left() + 14.0, r.center().y), 5.0, LIVE_RED);
            text(ui, Pos2::new(r.left() + 25.0, r.center().y), Align2::LEFT_CENTER, label, bold(13.0), Color32::WHITE);
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }

        // The message.
        if let Some(msg) = self.ctl.message.clone() {
            let w = text_width(ui, &msg, font(13.0)).min(main.width() - 40.0) + 20.0;
            let r = Rect::from_center_size(Pos2::new(main.center().x, full.top() + 86.0), Vec2::new(w, 30.0));
            ui.painter().rect_filled(r, 8, black(0x99));
            text_clipped(ui, r.center(), Align2::CENTER_CENTER, &msg, font(13.0), Color32::WHITE, w - 20.0);
        }

        // PTZ: one button that opens the pad, the PTZ lens's zoom above it.
        if live && self.ctl.has_ptz() {
            let lift = if below { full.bottom() - video_rect.bottom() } else if side { 0.0 } else { strip_h };
            let right = vo.picture.right().min(main.right()) - 10.0;
            let bottom = main.bottom() - lift - 4.0;
            self.ptz_controls(ui, m, &st, Pos2::new(right, bottom), main);
        }
        if !(live && self.ctl.has_ptz() && self.ptz_open) {
            self.pad_rect = None;
            self.more.open = false;
        }
        if let Some(pad) = self.pad_rect {
            self.more.show(ui, m, &mut self.ctl, Pos2::new(pad.right(), pad.top()), full.top() + 64.0);
        } else {
            // (Its answers still land with the pad closed: a new home clears the floating Home button.)
            self.more.poll(ui, m, &mut self.ctl);
        }

        // The stats panel.
        if self.stats.is_some() {
            let h = (main.height() - 64.0 - strip_h - 12.0).max(120.0);
            let r = Rect::from_min_size(Pos2::new(main.left() + 6.0, full.top() + 64.0), Vec2::new(320.0f32.min(main.width() - 12.0), h));
            self.stats_panel(ui, &st, r);
        }

        // The menu.
        if let Some(opened) = self.menu {
            let (_, close) = popup(ui, Id::unique("pl-menu-pop"), Pos2::new(hr.right(), hr.bottom() + 4.0), Align2::RIGHT_TOP, 290.0, opened, |ui| self.menu_body(ui, m, &st));
            if close {
                self.menu = None;
                self.escape_used = true;
            }
        }
        nav
    }

    fn keys(&mut self, ui: &Ui, m: &mut Model, st: &PlayerState) {
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (space, left, right, up, down, shift, mkey, lkey, esc, ekey) = ui.input(|i| {
            (i.key_pressed(Key::Space), i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.modifiers.shift, i.key_pressed(Key::M), i.key_pressed(Key::L), i.key_pressed(Key::Escape), i.key_pressed(Key::E))
        });
        if ui.input(|i| i.key_pressed(Key::F) && !i.modifiers.any()) {
            self.set_video_only(ui.ctx(), true);
        }
        if ekey {
            let open = m.settings.side_open();
            m.settings.set_side_open(!open);
        }
        let live = self.ctl.tab == "live";
        if esc && self.more.open {
            self.more.open = false;
            self.escape_used = true;
        } else if esc {
            if self.menu.is_some() || self.stats.is_some() || self.ptz_open {
                self.menu = None;
                if self.stats.is_some() { self.stats = None } else { self.ptz_open = false }
                self.escape_used = true;
            } else if self.view.zoomed() {
                self.view.reset_zoom();
                self.escape_used = true;
            }
        }
        if space && !live {
            if self.clip_style() { self.ctl.clip_play_pause() } else { self.ctl.toggle_play() }
        }
        if mkey {
            self.ctl.toggle_mute(m);
        }
        if lkey {
            self.ctl.go_live(false);
        }
        if live && self.ptz_open && self.ctl.has_ptz() {
            // Arrows move the PTZ lens only while its pad is open (a deliberate choice, never by accident).
            for (pressed, dir) in [(left, "left"), (right, "right"), (up, "up"), (down, "down")] {
                if pressed {
                    self.ctl.ptz(PtzOp::Move(dir.into()));
                }
            }
        } else if (left || right) && shift {
            self.ctl.next_event(right);
        } else if (left || right) && !live && self.ctl.mode.is_some() {
            let dir = if right { 1 } else { -1 };
            let total = match self.skip { Some((t, _)) if t.signum() == dir => t + 10 * dir, _ => 10 * dir };
            self.skip = Some((total, Instant::now()));
            self.skip_shown = Some((total, Instant::now()));
        }
        let _ = st;
    }

    fn toggle_recording(&mut self) {
        if self.capture.recording().is_some() {
            self.capture.stop_recording(&self.ctl.player);
        } else if let Err(e) = self.capture.start_recording(&self.ctl.player) {
            self.ctl.message = Some(format!("Couldn't start recording: {e}"));
        }
    }

    /// The event being watched: the clip, or on the 24/7 timeline the event under the playhead.
    fn current_event(&self, st: &PlayerState) -> Option<RecordedEvent> {
        if self.ctl.tab != "playback" {
            return None;
        }
        if self.ctl.mode == Some("clip") {
            return self.ctl.clip.clone();
        }
        let sec = self.ctl.head_sec(st)?;
        self.ctl.events.iter().find(|e| sec >= e.start_sec && sec <= e.end_sec.max(e.start_sec + 1)).cloned()
    }

    fn clip_style(&self) -> bool { self.ctl.mode == Some("clip") || (self.ctl.mode.is_none() && !self.ctl.timeline_view()) }

    /// Clock and day, transport, LIVE pill; then the timeline (`timeline_h` tall).
    fn strip(&mut self, ui: &mut Ui, m: &mut Model, st: &PlayerState, now: i64, inline: bool, panel: bool, timeline_h: f32) {
        let live = self.ctl.tab == "live";
        let clip_style = self.clip_style();
        let speed = !live && self.ctl.mode != Some("clip") && self.ctl.timeline_view();
        if !panel {
            if let Some(h) = self.ctl.hint.clone() {
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
                hint_pill(ui, &h, r.center());
            }
        }
        let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
        let cy = row.center().y;
        let clock = if live { clock12(self.ctl.now_sec(now).clamp(0, DAY - 1), true) } else { self.ctl.head_sec(st).map(|s| clock12(s, true)).unwrap_or_else(|| "–:––:––".into()) };
        let cr = text(ui, Pos2::new(row.left() + 4.0, cy), Align2::LEFT_CENTER, &clock, bold(14.0), Color32::WHITE);
        let mut x = cr.right() + 6.0;
        if icon_button(ui, Pos2::new(x + 16.0, cy), 32.0, Icon::Left, 16.0, Color32::WHITE, Id::unique("pl-prevday"), true).on_hover_text("Previous day").clicked() {
            if let Some(d) = self.ctl.day.pred_opt() {
                self.ctl.set_day(d, true);
            }
        }
        x += 32.0;
        let dl = text(ui, Pos2::new(x, cy), Align2::LEFT_CENTER, day_label(self.ctl.day), font(12.0), white(0xCC));
        x = dl.right();
        if !self.ctl.is_today() {
            if icon_button(ui, Pos2::new(x + 16.0, cy), 32.0, Icon::Right, 16.0, Color32::WHITE, Id::unique("pl-nextday"), true).on_hover_text("Next day").clicked() {
                let next = self.ctl.day.succ_opt().unwrap();
                if next == util::today() && self.ctl.can_live() {
                    self.ctl.go_live(false)
                } else {
                    self.ctl.set_day(next, true)
                }
            }
            x += 32.0;
        }
        if self.ctl.loading {
            spinner(ui, Pos2::new(x + 14.0, cy), 6.0, Color32::WHITE, 2.0);
        }
        // LIVE / behind · Go live at the right.
        let mut rx = row.right() - 4.0;
        if self.ctl.can_live() {
            let w = self.live_pill(ui, Pos2::new(rx, cy), st, now);
            rx -= w + 8.0;
        }
        if inline && speed {
            let w = self.speed_chip(ui, m, Pos2::new(rx, cy));
            rx -= w + 8.0;
        }
        let _ = rx;
        if inline && !live {
            self.transport(ui, Pos2::new(row.center().x, cy), st, clip_style, false);
        }
        if !live && !inline {
            let (r2, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
            self.transport(ui, r2.center(), st, clip_style, true);
            if speed {
                self.speed_chip(ui, m, Pos2::new(r2.right() - 4.0, r2.center().y));
            }
        }
        // The timeline.
        let now_sec = if self.ctl.is_today() { Some(self.ctl.now_sec(now)) } else { None };
        let now_f = now_sec.map(|_| (util::now_ms() as f64 / 1000.0 - self.ctl.day_start_sec() as f64) as f32);
        let head = if live { now_sec } else { self.ctl.head_sec(st) };
        let pending = now_sec.and_then(|n| self.ctl.pending_from(n));
        let d = self.ctl.day;
        let short = |d: chrono::NaiveDate| { let l = day_label(d); if l == "Today" || l == "Yesterday" { l } else { util::weekday_month_day(d) } };
        let inp = timeline::Input {
            ranges: &self.ctl.ranges,
            events: &self.ctl.events,
            now_sec,
            now_f,
            playhead: head,
            span: self.ctl.span,
            live,
            pending_from: pending,
            live_offered: now_sec.is_some() && self.ctl.can_live(),
            prev: self.ctl.prev_day.as_ref(),
            next: self.ctl.next_day.as_ref(),
            has_next: !self.ctl.is_today(),
            day_key: d.num_days_from_ce_i64(),
            prev_label: short(d.pred_opt().unwrap()),
            next_label: short(d.succ_opt().unwrap()),
            scrubbable: self.ctl.timeline_view() || !live,
            snap_to_events: !self.ctl.timeline_view(),
        };
        let out = self.timeline.show(ui, &inp, timeline_h);
        if let Some(s) = out.span {
            self.ctl.span = s;
        }
        if let Some(band) = out.live {
            self.ctl.go_live(band);
        }
        if let Some(s) = out.seek {
            self.ctl.seek_near(s);
        }
    }

    fn transport(&mut self, ui: &Ui, center: Pos2, st: &PlayerState, clip_style: bool, big: bool) {
        let gap = if big { 14.0 } else { 4.0 };
        let size = if big { 46.0 } else { 38.0 };
        let ended = self.ctl.mode == Some("clip") && matches!(st.phase, Phase::Ended | Phase::Error);
        let l = center - Vec2::new(size / 2.0 + gap + 16.0, 0.0);
        let r = center + Vec2::new(size / 2.0 + gap + 16.0, 0.0);
        if icon_button(ui, l, 32.0, Icon::PrevClip, 16.0, Color32::WHITE, Id::unique("pl-prev"), true).on_hover_text(if clip_style { "Previous clip (Shift+←)" } else { "Previous event (Shift+←)" }).clicked() {
            self.ctl.next_event(false);
        }
        let pr = Rect::from_center_size(center, Vec2::splat(size));
        let resp = click(ui, pr, Id::unique("pl-play")).on_hover_text("Play or pause (Space)");
        ui.painter().circle_filled(center, size / 2.0, if resp.hovered() { Color32::from_gray(225) } else { Color32::WHITE });
        let playing_icon = if self.ctl.paused || self.ctl.mode.is_none() || ended { Icon::Play } else { Icon::Pause };
        icons::paint_at(ui.painter(), playing_icon, center, if big { 20.0 } else { 18.0 }, Color32::from_rgb(0x11, 0x11, 0x11));
        if resp.clicked() {
            if clip_style { self.ctl.clip_play_pause() } else { self.ctl.toggle_play() }
        }
        if icon_button(ui, r, 32.0, Icon::NextClip, 16.0, Color32::WHITE, Id::unique("pl-next"), true).on_hover_text(if clip_style { "Next clip (Shift+→)" } else { "Next event (Shift+→)" }).clicked() {
            self.ctl.next_event(true);
        }
    }

    /// Returns the width used (right-aligned at `right_center`).
    fn speed_chip(&mut self, ui: &Ui, m: &mut Model, right_center: Pos2) -> f32 {
        let s = format!("{}×", self.ctl.speed);
        let w = text_width(ui, &s, bold(12.0)) + 24.0;
        let r = Rect::from_min_size(Pos2::new(right_center.x - w, right_center.y - 14.0), Vec2::new(w, 28.0));
        let resp = click(ui, r, Id::unique("pl-speed")).on_hover_text("Playback speed");
        ui.painter().rect_filled(r, 14, if resp.hovered() { white(0x77) } else { white(0x55) });
        text(ui, r.center(), Align2::CENTER_CENTER, s, bold(12.0), Color32::WHITE);
        if resp.clicked() {
            let speeds = [1, 2, 4, 8, 16];
            let i = speeds.iter().position(|v| *v == self.ctl.speed).unwrap_or(0);
            self.ctl.change_speed(m, speeds[(i + 1) % speeds.len()]);
        }
        w
    }

    /// Red LIVE at the live edge (its dot pulsing while live is on its way); behind it, "2 min behind · Go live".
    fn live_pill(&mut self, ui: &Ui, right_center: Pos2, st: &PlayerState, now: i64) -> f32 {
        if self.ctl.tab == "live" {
            let w = text_width(ui, "LIVE", bold(12.0)) + 32.0;
            let r = Rect::from_min_size(Pos2::new(right_center.x - w, right_center.y - 13.0), Vec2::new(w, 26.0));
            let resp = click(ui, r, Id::unique("pl-live")).on_hover_text("Live (L)");
            ui.painter().rect_filled(r, 13, if resp.hovered() { Color32::from_rgb(0xFF, 0x55, 0x4B) } else { LIVE_RED });
            let a = if self.ctl.pending == Some("live") {
                ui.ctx().request_repaint_after(Duration::from_millis(33));
                0.3 + 0.7 * ((ui.input(|i| i.time) * std::f64::consts::PI / 0.65).sin().abs() as f32)
            } else {
                1.0
            };
            ui.painter().circle_filled(Pos2::new(r.left() + 13.5, r.center().y), 3.5, alpha(Color32::WHITE, a));
            text(ui, Pos2::new(r.left() + 21.0, r.center().y), Align2::LEFT_CENTER, "LIVE", bold(12.0), Color32::WHITE);
            if resp.clicked() {
                self.ctl.go_live(false);
            }
            w
        } else {
            let behind = self.ctl.behind_sec(st, now);
            let label = match behind { Some(b) => format!("{} · Go live", util::behind_label(b)), None => "Go live".into() };
            let w = text_width(ui, &label, bold(12.0)) + 40.0;
            let r = Rect::from_min_size(Pos2::new(right_center.x - w, right_center.y - 13.0), Vec2::new(w, 26.0));
            let resp = click(ui, r, Id::unique("pl-golive")).on_hover_text("Go live (L)");
            ui.painter().rect_filled(r, 13, if resp.hovered() { white(0x55) } else { white(0x33) });
            ui.painter().rect_stroke(r, 13, Stroke::new(1.0, white(0x40)), StrokeKind::Inside);
            text(ui, Pos2::new(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, &label, bold(12.0), Color32::WHITE);
            icons::paint_at(ui.painter(), Icon::FastForward, Pos2::new(r.right() - 17.0, r.center().y), 14.0, Color32::WHITE);
            if resp.clicked() {
                self.ctl.go_live(false);
            }
            w
        }
    }

    fn status_overlay(&self, ui: &Ui, st: &PlayerState, r: Rect) {
        let c = r.center();
        if (self.ctl.pending == Some("live") || self.ctl.pending == Some("clip")) && st.handing_over {
            let label = if self.ctl.pending == Some("live") { "Going live" } else { "Opening the clip" };
            let w = text_width(ui, label, bold(13.0)) + 50.0;
            let pr = Rect::from_center_size(c, Vec2::new(w, 34.0));
            ui.painter().rect_filled(pr, 17, black(0x99));
            spinner(ui, Pos2::new(pr.left() + 21.0, c.y), 6.0, Color32::WHITE, 2.0);
            text(ui, Pos2::new(pr.left() + 36.0, c.y), Align2::LEFT_CENTER, label, bold(13.0), Color32::WHITE);
            return;
        }
        if let Some(s) = st.seeking_to {
            if st.phase != Phase::Error {
                ui.painter().rect_filled(r, 0, black(0x99));
                spinner(ui, c, 15.0, Color32::WHITE, 3.0);
                let sec = ((s / 1000) - self.ctl.day_start_sec()) as i32;
                if self.ctl.tab == "playback" && (0..DAY).contains(&sec) {
                    text(ui, c + Vec2::new(0.0, 34.0), Align2::CENTER_CENTER, format!("Seeking to {}", clock12(sec, true)), bold(13.0), Color32::WHITE);
                }
                return;
            }
        }
        let note = |s: &str| {
            let w = text_width(ui, s, font(13.0)).min(r.width() - 40.0) + 20.0;
            let br = Rect::from_center_size(c, Vec2::new(w, 36.0));
            ui.painter().rect_filled(br, 8, black(0xAA));
            text_clipped(ui, c, Align2::CENTER_CENTER, s, font(13.0), Color32::WHITE, w - 20.0);
        };
        match st.phase {
            Phase::Connecting => spinner(ui, c, 15.0, Color32::WHITE, 3.0),
            Phase::Error => note(st.error.as_deref().unwrap_or("Stream error")),
            Phase::Ended if self.ctl.tab == "live" => note("Stream ended"),
            _ => {}
        }
    }

    /// The aim crosshair over the wide lens: drag it onto something and let go, and the PTZ lens turns to it.
    fn crosshair(&mut self, ui: &mut Ui, wide: Rect, hole: Option<Rect>) {
        if wide.width() < 10.0 || wide.height() < 10.0 {
            return;
        }
        if !self.aim_drag && hole.is_some_and(|h| h.contains(Pos2::new(wide.left() + self.aim.x * wide.width(), wide.top() + self.aim.y * wide.height()))) {
            self.aim = Vec2::new(0.5, 0.5); // (not parked on the PiP's PTZ inset)
        }
        let c = Pos2::new(wide.left() + self.aim.x * wide.width(), wide.top() + self.aim.y * wide.height());
        let hit = Rect::from_center_size(c, Vec2::splat(64.0));
        let resp = ui.interact(hit, Id::unique("pl-crosshair"), Sense::drag());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
        }
        if resp.drag_started() {
            self.aim_drag = true;
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            self.aim = Vec2::new((self.aim.x + d.x / wide.width()).clamp(0.0, 1.0), (self.aim.y + d.y / wide.height()).clamp(0.0, 1.0));
        }
        if resp.drag_stopped() {
            self.aim_drag = false;
            // Let go over the picture-in-picture's PTZ inset: that isn't the wide lens, so nothing to aim at.
            let at = Pos2::new(wide.left() + self.aim.x * wide.width(), wide.top() + self.aim.y * wide.height());
            if !hole.is_some_and(|h| h.contains(at)) {
                self.ctl.aim_at(self.aim.x, self.aim.y);
                self.aim_pulse = Some(Instant::now());
            }
        }
        let p = ui.painter();
        if let Some(t) = self.aim_pulse {
            let f = t.elapsed().as_secs_f32() / 0.7;
            if f < 1.0 {
                p.circle_stroke(c, 10.0 + f * 26.0, Stroke::new(2.0, white(((1.0 - f) * 180.0) as u8)));
                ui.ctx().request_repaint();
            } else {
                self.aim_pulse = None;
            }
        }
        let ink = if self.aim_drag { Color32::from_rgb(0x3D, 0xC8, 0xFF) } else { Color32::WHITE };
        let scale = if self.aim_drag { 1.18 } else { 1.0 };
        draw_mark(p, &self.ctl.crosshair, c, ink, scale);
    }

    fn ptz_controls(&mut self, ui: &mut Ui, m: &mut Model, st: &PlayerState, right_bottom: Pos2, area: Rect) {
        let mut bottom = right_bottom.y;
        if self.ptz_open {
            // The preset tiles (16:9, as the PTZ lens) grow with the window: about an eighth of its width, at most half
            // its height for the pad, 96–200 px wide.
            let tw = (area.width() * 0.13).min((area.height() * 0.5 - 60.0) / 2.0 * 16.0 / 9.0).clamp(96.0, 200.0).round();
            let th = (tw * 9.0 / 16.0).round();
            let gap = 8.0;
            let pad_w = 176.0 + 2.0 * tw + gap + 14.0;
            let pad_h = (44.0 + 2.0 * th + gap + 14.0).max(176.0);
            let pad = Rect::from_min_max(Pos2::new(right_bottom.x - pad_w, bottom - pad_h), Pos2::new(right_bottom.x, bottom));
            ui.painter().rect_filled(pad, 16, black(0x40));
            ui.painter().rect_stroke(pad, 16, Stroke::new(1.0, white(0x33)), StrokeKind::Inside);
            if icon_button(ui, Pos2::new(pad.right() - 20.0, pad.top() + 20.0), 32.0, Icon::Close, 14.0, white(0xB3), Id::unique("ptz-close"), true).on_hover_text("Hide pan and tilt (Esc)").clicked() {
                self.ptz_open = false;
            }
            self.pad_rect = Some(pad);
            self.more.load_pad();
            let more_tip = "More: speed, tracking, calibration, cruise, saved views";
            if icon_button(ui, Pos2::new(pad.right() - 54.0, pad.top() + 20.0), 32.0, Icon::More, 16.0, if self.more.open { ACCENT } else { white(0xD9) }, Id::unique("ptz-more"), true).on_hover_text(more_tip).clicked() {
                self.more.toggle();
            }
            // The pad.
            let pc = Pos2::new(pad.left() + 84.0, pad.center().y);
            let b = 46.0 + 4.0;
            for (dx, dy, icon, op, tip) in [
                (0.0, -1.0, Icon::Up, Some("up"), "Tilt up (↑)"),
                (-1.0, 0.0, Icon::Left, Some("left"), "Pan left (←)"),
                (0.0, 0.0, Icon::Home, None, "Home"),
                (1.0, 0.0, Icon::Right, Some("right"), "Pan right (→)"),
                (0.0, 1.0, Icon::Down, Some("down"), "Tilt down (↓)"),
            ] {
                let r = Rect::from_center_size(pc + Vec2::new(dx * b, dy * b), Vec2::splat(46.0));
                let resp = click(ui, r, Id::unique(("ptz-pad", icon as u8))).on_hover_text(tip);
                ui.painter().rect_filled(r, 10, if resp.hovered() { Color32::from_rgb(0x2A, 0x2F, 0x3A) } else { PANEL2 });
                icons::paint_at(ui.painter(), icon, r.center(), 20.0, TEXT);
                if resp.clicked() {
                    match op {
                        Some(d) => self.ctl.ptz(PtzOp::Move(d.into())),
                        None => {
                            self.ctl.go_to_preset(None);
                        }
                    }
                }
            }
            // Presets: click to go there (preview: never overwriting it), hold to save into it. 2 × 2 tiles, each the
            // slot's picture (its number small in the corner).
            let px = pad.left() + 176.0;
            text(ui, Pos2::new(px, pad.top() + 20.0), Align2::LEFT_CENTER, "Presets · hold to save", font(12.0), white(0xE6));
            for i in 0..4 {
                let r = Rect::from_min_size(Pos2::new(px + (i % 2) as f32 * (tw + gap), pad.top() + 44.0 + (i / 2) as f32 * (th + gap)), Vec2::new(tw, th));
                let resp = ui.interact(r, Id::unique(("ptz-preset", i)), Sense::click_and_drag()).on_hover_text(format!("Preset {}: click to go there, hold to save here", i + 1));
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let state = self.ctl.preset_state.get(&i).map(|s| s.0);
                let holding = self.preset_press.filter(|p| p.0 == i);
                if resp.is_pointer_button_down_on() {
                    if holding.is_none() {
                        self.preset_press = Some((i, Instant::now()));
                    } else if let Some((_, t)) = holding {
                        if t.elapsed() >= Duration::from_millis(600) {
                            self.preset_press = Some((i, Instant::now() + Duration::from_secs(3600)));
                            self.ctl.save_preset(i);
                        }
                        ui.ctx().request_repaint_after(Duration::from_millis(30));
                    }
                } else if let Some((_, t)) = holding {
                    // Released before the hold: a click (go there).
                    if t <= Instant::now() && t.elapsed() < Duration::from_millis(600) && resp.hovered() {
                        self.ctl.go_to_preset(Some(i));
                    }
                    self.preset_press = None;
                }
                let (pic, empty, loading) = self.more.pad_tile(i);
                ui.painter().rect_filled(r, 9, if resp.hovered() { Color32::from_rgb(0x2A, 0x2F, 0x3A) } else { PANEL2 });
                match pic {
                    Some(tex) if !empty => paint_ptz_lens(ui, tex, r, egui::CornerRadius::same(9)),
                    // Still being read: a spinner; "Empty" only once the camera says nothing is saved there.
                    _ if state.is_none() && loading => spinner(ui, r.center(), 7.0, MUTED, 2.0),
                    _ if state.is_none() && empty => {
                        text(ui, r.center(), Align2::CENTER_CENTER, "Empty", font(12.0), MUTED);
                    }
                    _ => {}
                }
                // Saving / saved: dimmed under a spinner or a tick; the edge green when saved, red when it failed.
                if matches!(state, Some(0) | Some(1)) {
                    ui.painter().rect_filled(r, 9, black(0x66));
                }
                let edge = match state { Some(1) => Stroke::new(1.5, OK), Some(2) => Stroke::new(1.5, BAD), _ if resp.hovered() => Stroke::new(1.0, white(0x66)), _ => Stroke::new(1.0, white(0x33)) };
                ui.painter().rect_stroke(r, 9, edge, StrokeKind::Inside);
                if let Some((_, t)) = self.preset_press.filter(|p| p.0 == i) {
                    if t <= Instant::now() {
                        let f = (t.elapsed().as_secs_f32() / 0.6).min(1.0);
                        ui.painter().rect_filled(Rect::from_min_size(Pos2::new(r.left(), r.bottom() - 3.0), Vec2::new(r.width() * f, 3.0)), 1, ACCENT);
                    }
                }
                match state {
                    Some(0) => spinner(ui, r.center(), 7.0, Color32::WHITE, 2.0),
                    Some(1) => icons::paint_at(ui.painter(), Icon::Check, r.center(), 20.0, Color32::WHITE),
                    _ => {}
                }
                // The slot's number, small, in the corner.
                let nc = Pos2::new(r.left() + 4.0 + 8.5, r.top() + 4.0 + 8.5);
                ui.painter().circle_filled(nc, 8.5, black(0x99));
                text(ui, nc, Align2::CENTER_CENTER, (i + 1).to_string(), bold(10.0), Color32::WHITE);
            }
            bottom = pad.top() - 10.0;
        } else {
            // Turned away from home (from here): a smaller Home button under the joystick takes it back in one click.
            if self.ctl.ptz_away {
                let hc = Pos2::new(right_bottom.x - 26.0, bottom - 22.0);
                if glass_button(ui, hc, 44.0, Icon::Home, 22.0, Id::unique("ptz-home-quick")).on_hover_text("Back to the home position").clicked() {
                    self.ctl.go_to_preset(None);
                }
                bottom -= 54.0;
            }
            let c = Pos2::new(right_bottom.x - 26.0, bottom - 26.0);
            if glass_button(ui, c, 52.0, Icon::Joystick, 26.0, Id::unique("ptz-open")).on_hover_text("Pan and tilt").clicked() {
                self.ptz_open = true;
            }
            bottom -= 62.0;
        }
        // The PTZ lens's zoom, whenever that lens is in view (a one-lens pan/tilt camera's picture is all PTZ lens).
        let zoomable = if self.ctl.dual_lens() { video::ptz_visible(st.width, st.height, &self.ctl.lens) } else { st.width > 0 };
        if zoomable {
            let z = self.ctl.ptz_zoom;
            let rail = Rect::from_min_max(Pos2::new(right_bottom.x - 48.0, bottom - 120.0), Pos2::new(right_bottom.x - 4.0, bottom));
            ui.painter().rect_filled(rail, 22, black(0x40));
            ui.painter().rect_stroke(rail, 22, Stroke::new(1.0, white(0x33)), StrokeKind::Inside);
            if icon_button(ui, Pos2::new(rail.center().x, rail.top() + 22.0), 38.0, Icon::Plus, 18.0, Color32::WHITE, Id::unique("ptz-zin"), z < 8).on_hover_text("Zoom the PTZ lens in").clicked() {
                self.ctl.zoom_ptz(m, z + 1);
            }
            let lr = Rect::from_center_size(rail.center(), Vec2::new(38.0, 26.0));
            let lresp = click_enabled(ui, lr, Id::unique("ptz-z1"), z > 1).on_hover_text("Back to 1×");
            if z > 1 {
                ui.painter().rect_filled(lr, 13, Color32::WHITE);
            }
            text(ui, lr.center(), Align2::CENTER_CENTER, format!("{z}×"), bold(12.0), if z > 1 { Color32::from_rgb(0x11, 0x11, 0x11) } else { white(0xD9) });
            if lresp.clicked() {
                self.ctl.zoom_ptz(m, 1);
            }
            if icon_button(ui, Pos2::new(rail.center().x, rail.bottom() - 22.0), 38.0, Icon::Minus, 18.0, Color32::WHITE, Id::unique("ptz-zout"), z > 1).on_hover_text("Zoom the PTZ lens out").clicked() {
                self.ctl.zoom_ptz(m, z - 1);
            }
        }
    }

    fn menu_body(&mut self, ui: &mut Ui, m: &mut Model, st: &PlayerState) {
        ui.spacing_mut().item_spacing.y = 6.0;
        // A dual-lens camera: the S4 (whose live picture may be one lens), or any stacked picture.
        let dual = self.ctl.dual_lens() || video::stacked(st.width, st.height);
        let label = |ui: &mut Ui, s: &str| {
            ui.add(egui::Label::new(egui::RichText::new(s).font(font(12.0)).color(MUTED)).selectable(false));
        };
        if dual {
            icon_label(ui, Icon::Lens, "Lens");
            // Live, the S4 sends just the lens chosen; recordings hold both, cropped here (picture-in-picture is
            // live only: there it shows as both).
            let pip_live = self.ctl.tab == "live" && self.ctl.dual_lens();
            let shown = if pip_live { self.ctl.lens.clone() } else { video::stacked_view(&self.ctl.lens).to_string() };
            if let Some(v) = segmented(ui, &[("both", "Both"), ("wide", "Wide"), ("ptz", "PTZ")], &shown, Id::unique("mn-lens")) {
                self.ctl.choose_lens(m, &v);
                self.view.reset_zoom();
            }
            if pip_live {
                ui.add_space(4.0);
                icon_label(ui, Icon::Pip, "Picture in picture");
                if let Some(v) = segmented(ui, &[("pip", "Wide main"), ("pipptz", "PTZ main")], &shown, Id::unique("mn-pip")) {
                    self.ctl.choose_lens(m, &v);
                    self.view.reset_zoom();
                }
            }
            ui.add_space(6.0);
        }
        if self.ctl.tab == "playback" && self.ctl.timeline_view() && self.ctl.mode != Some("clip") {
            icon_label(ui, Icon::FastForward, "Speed");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for sp in [1, 2, 4, 8, 16] {
                    if small_chip(ui, &format!("{sp}×"), self.ctl.speed == sp, Id::unique(("mn-speed", sp))) {
                        self.ctl.change_speed(m, sp);
                    }
                }
            });
            ui.add_space(6.0);
        }
        if !self.ctl.timeline_view() {
            icon_label(ui, Icon::Repeat, "When a clip ends");
            if let Some(v) = segmented(ui, &[("next", "Next"), ("loop", "Loop"), ("stop", "Stop")], &self.ctl.clip_end.clone(), Id::unique("mn-clipend")) {
                self.ctl.choose_clip_end(m, &v);
            }
            ui.add_space(6.0);
        }
        if self.ctl.tab == "live" && video::wide_region(st.width, st.height, &self.ctl.lens).is_some() && self.ctl.dual_lens() && self.ctl.has_ptz() {
            icon_label(ui, Icon::Target, "Aim crosshair");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (k, name) in CROSSHAIRS {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                    let resp = click(ui, r, Id::unique(("mn-cross", k))).on_hover_text(name);
                    let on = self.ctl.crosshair == k;
                    ui.painter().rect_filled(r, 10, if on { alpha(ACCENT, 0.35) } else if resp.hovered() { Color32::from_rgb(0x2A, 0x2F, 0x3A) } else { PANEL2 });
                    if k == "OFF" {
                        ui.painter().line_segment([r.center() + Vec2::new(-7.0, 7.0), r.center() + Vec2::new(7.0, -7.0)], Stroke::new(1.6, Color32::WHITE));
                    } else {
                        draw_mark(ui.painter(), k, r.center(), Color32::WHITE, 0.8);
                    }
                    if resp.clicked() {
                        self.ctl.choose_crosshair(m, k);
                    }
                }
            });
            ui.add_space(6.0);
        }
        // Live view resolution, as eufy's app offers it for this camera (short labels to fit the menu).
        if let (true, Some(res)) = (self.ctl.tab == "live", self.ctl.resolution.clone().filter(|r| !r.options.is_empty())) {
            icon_label(ui, Icon::Resolution, "Resolution");
            let values: Vec<String> = res.options.iter().map(|o| o.value.to_string()).collect();
            let opts: Vec<(&str, &str)> = res.options.iter().zip(&values).map(|(o, v)| (v.as_str(), short_resolution(o.label))).collect();
            let cur = res.value.map(|v| v.to_string()).unwrap_or_default();
            if let Some(v) = segmented(ui, &opts, &cur, Id::unique("mn-res")) {
                if let Ok(v) = v.parse() {
                    self.ctl.set_resolution(v);
                }
            }
            ui.add_space(6.0);
        }
        if let (true, Some(nv)) = (self.ctl.tab == "live", self.ctl.night_vision) {
            icon_label(ui, Icon::Moon, "Night vision");
            if let Some(v) = segmented(ui, &NV_OPTIONS, &nv.to_string(), Id::unique("mn-nv")) {
                if let Ok(v) = v.parse() {
                    self.ctl.set_night_vision(v);
                }
            }
            ui.add_space(6.0);
        }
        // Keep: a snapshot, live recording, this event's clip.
        if st.width > 0 && menu_icon_item(ui, Icon::Camera, "Save a snapshot", Id::unique("mn-snap")) {
            self.capture.snapshot(&self.ctl.player, &self.ctl.lens);
        }
        if self.ctl.tab == "live" && st.width > 0 {
            let rec = self.capture.recording().is_some();
            if menu_icon_item(ui, Icon::Record, if rec { "Stop recording" } else { "Record live" }, Id::unique("mn-rec")) {
                self.toggle_recording();
            }
        }
        if let Some(e) = self.current_event(st) {
            let busy = self.capture.saving_clip();
            if menu_icon_item(ui, Icon::Download, if busy { "Saving the clip…" } else { "Save this event's clip" }, Id::unique("mn-clip")) && !busy {
                match self.capture.save_clip(&e) {
                    Ok(()) => self.ctl.show_hint("Saving the clip…"),
                    Err(err) => self.ctl.message = Some(format!("Couldn't save the clip: {err}")),
                }
            }
        }
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
        let resp = click(ui, r, Id::unique("mn-sound"));
        ui.painter().rect_filled(r, 8, hover_tint(&resp));
        icons::paint_at(ui.painter(), if self.ctl.muted { Icon::Mute } else { Icon::Sound }, Pos2::new(r.left() + 13.0, r.center().y), 18.0, TEXT);
        text(ui, Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, if self.ctl.muted { "Sound off (M)" } else { "Sound on (M)" }, font(14.0), TEXT);
        if resp.clicked() {
            self.ctl.toggle_mute(m);
        }
        if self.ctl.tab == "live" && st.phase == Phase::Playing {
            label(ui, &format!("first frame {:.1} s · buffer {} ms · {:.0} fps · {}×{}", st.first_frame_ms as f64 / 1000.0, st.jitter_ms, st.fps, st.width, st.height));
        }
        let total: i32 = self.ctl.ranges.iter().map(|r| r.1 - r.0).sum();
        label(ui, &format!("{}{}", plural(self.ctl.events.len(), "event"), if total > 0 { format!(" · 24/7 {:.1} h", total as f64 / 3600.0) } else { String::new() }));
    }

    fn stats_panel(&mut self, ui: &mut Ui, st: &PlayerState, r: Rect) {
        let Some(s) = self.stats.as_mut() else { return };
        let now = Instant::now();
        if now >= s.next {
            s.next = now + Duration::from_millis(500);
            s.window.push_back((now, st.rx_bytes));
            while s.window.len() > 5 {
                s.window.pop_front();
            }
            let (t0, b0) = s.window[0];
            let dt = now.duration_since(t0).as_secs_f32();
            s.kbps = if dt > 0.0 { (st.rx_bytes.saturating_sub(b0)) as f32 * 8.0 / 1000.0 / dt } else { 0.0 };
            s.link = self.ctl.link_stats();
            let i = s.count % 120;
            s.rate[i] = s.kbps;
            s.buffer[i] = st.jitter_ms as f32;
            s.fps[i] = st.fps as f32;
            s.audio[i] = st.audio.as_ref().map(|a| a.queue_ms as f32).unwrap_or(0.0);
            s.count += 1;
        }
        ui.ctx().request_repaint_after(s.next.saturating_duration_since(now));
        ui.painter().rect_filled(r, 16, Color32::from_rgba_unmultiplied(0x10, 0x13, 0x18, 0xC0));
        ui.painter().rect_stroke(r, 16, Stroke::new(1.0, white(0x33)), StrokeKind::Inside);
        let mut close = false;
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(14.0)));
        c.set_clip_rect(r.shrink(2.0));
        egui::ScrollArea::vertical().id_salt("stats-scroll").auto_shrink([false, true]).show(&mut c, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let (hr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
            text(ui, Pos2::new(hr.left(), hr.center().y), Align2::LEFT_CENTER, "Connection", bold(15.0), Color32::WHITE);
            if icon_button(ui, Pos2::new(hr.right() - 16.0, hr.center().y), 32.0, Icon::Close, 16.0, white(0xB3), Id::unique("stats-close"), true).clicked() {
                close = true;
            }
            let route = s.link.as_ref().and_then(|l| l.route.clone()).or(self.ctl.route.clone());
            let (path, tint) = match route.as_deref() {
                Some("local") => ("Local network (straight to the HomeBase)", Color32::from_rgb(0x39, 0xFF, 0x88)),
                Some("remote") => ("Internet, direct to the HomeBase", Color32::from_rgb(0x3D, 0xC8, 0xFF)),
                Some("relay") => ("Internet, through a eufy relay", Color32::from_rgb(0x3D, 0xC8, 0xFF)),
                _ => ("Not connected", MUTED),
            };
            ui.add(egui::Label::new(egui::RichText::new(path).font(bold(13.0)).color(tint)));
            ui.add_space(4.0);
            let mb = |b: i64| if b >= 1_000_000 { format!("{:.1} MB", b as f64 / 1e6) } else { format!("{:.0} KB", b as f64 / 1e3) };
            let l = s.link.clone();
            stat_line(ui, "Round trip", &l.as_ref().and_then(|l| l.rtt_ms).map(|v| format!("{v} ms")).unwrap_or("—".into()));
            stat_line(ui, "Packets", &l.as_ref().map(|l| format!("{} · {}{}", l.datagrams, mb(l.bytes), if l.gaps > 0 { format!(" · {} lost", l.gaps) } else { String::new() })).unwrap_or("—".into()));
            stat_line(ui, "Sessions", &l.as_ref().map(|l| l.sessions.to_string()).unwrap_or("—".into()));
            stat_line(ui, "Video", &if st.width > 0 { format!("{}×{} · {:.0} fps", st.width, st.height, st.fps) } else { "—".into() });
            stat_line(ui, "Decoder", if st.decoder.is_empty() { "—" } else { &st.decoder });
            stat_line(ui, "First frame", &if st.first_frame_ms > 0 { format!("{} ms", st.first_frame_ms) } else { "—".into() });
            stat_line(ui, "Dropped frames", &st.dropped.to_string());
            let stalls = if st.stalls == 0 { "none".to_string() } else {
                let ago = (util::now_ms() - st.last_stall_at_ms) / 1000;
                format!("{} · longest {:.1} s · last {}", st.stalls, st.longest_stall_ms as f64 / 1000.0, if ago < 90 { format!("{ago} s ago") } else { format!("{} min ago", ago / 60) })
            };
            stat_line(ui, "Stalls", &stalls);
            if self.ctl.recoveries > 0 {
                stat_line(ui, "Reconnected", &format!("{}× after video stopped", self.ctl.recoveries));
            }
            let quiet = if st.last_video_ns != 0 { (eufy_media::now_ns() - st.last_video_ns) / 1_000_000 } else { 0 };
            if quiet > 1000 {
                stat_line(ui, "No video for", &format!("{:.1} s", quiet as f64 / 1000.0));
            }
            ui.add_space(6.0);
            graph(ui, "Data rate", &if s.kbps >= 1000.0 { format!("{:.1} Mbit/s", s.kbps / 1000.0) } else { format!("{:.0} kbit/s", s.kbps) }, &s.rate, s.count, Color32::from_rgb(0x3D, 0xC8, 0xFF));
            graph(ui, "Buffer", &format!("{} ms", st.jitter_ms), &s.buffer, s.count, Color32::from_rgb(0x39, 0xFF, 0x88));
            graph(ui, "Frame rate", &format!("{:.0} fps", st.fps), &s.fps, s.count, Color32::from_rgb(0xFF, 0xC1, 0x45));
            if let Some(au) = &st.audio {
                ui.add_space(6.0);
                ui.add(egui::Label::new(egui::RichText::new("Audio").font(bold(13.0)).color(Color32::WHITE)));
                let codec = if au.codec == "eld" { "AAC-ELD".to_string() } else if au.codec.matches('/').count() == 2 { "AAC".into() } else { au.codec.to_uppercase() };
                stat_line(ui, "Format", &format!("{codec} · {} kHz · {}{}", au.rate as f64 / 1000.0, if au.channels >= 2 { "stereo" } else { "mono" }, if au.muted { " · muted" } else { "" }));
                stat_line(ui, "Queue", &format!("{} ms (aim {} ms){}", au.queue_ms, au.level_ms, if au.speed != 1.0 { format!(" · playing at {:.0}%", au.speed * 100.0) } else { String::new() }));
                let g = if au.underruns == 0 && au.dropped == 0 && au.rebuffers == 0 { "none".to_string() } else {
                    [(au.underruns > 0).then(|| format!("{} ran dry", au.underruns)), (au.rebuffers > 0).then(|| format!("{} restarts", au.rebuffers)), (au.dropped > 0).then(|| format!("{} frames dropped", au.dropped))].into_iter().flatten().collect::<Vec<_>>().join(" · ")
                };
                stat_line(ui, "Glitches", &g);
                graph(ui, "Sound queued", &format!("{} ms", au.queue_ms), &s.audio, s.count, Color32::from_rgb(0xB9, 0x8C, 0xFF));
            }
        });
        if close {
            self.stats = None;
        }
    }

    /// The day's clips as rows (a 24/7 camera's events newest first), `current` highlighted and kept in view.
    fn clip_list(&mut self, ui: &mut Ui, m: &mut Model, current: Option<String>, newest_first: bool) {
        // The one just clicked shows at once; once it's the one playing, the playing one leads again.
        if self.ctl.picked.is_some() && self.ctl.picked == current {
            self.ctl.picked = None;
        }
        let current = self.ctl.picked.clone().or(current);
        // (Rows are read in place, in either order: no copy of the day's events each frame.)
        let events: &[RecordedEvent] = &self.ctl.events;
        let n = events.len();
        let at = |k: usize| if newest_first { &events[n - 1 - k] } else { &events[k] };
        if events.is_empty() {
            let r = ui.max_rect();
            if self.ctl.loading {
                spinner(ui, Pos2::new(r.center().x, r.top() + 40.0), 12.0, MUTED, 2.0);
            } else {
                let l = day_label(self.ctl.day);
                let l = if l == "Today" || l == "Yesterday" { l.to_lowercase() } else { l };
                text(ui, Pos2::new(r.center().x, r.top() + 40.0), Align2::CENTER_CENTER, format!("No events on {l}."), font(14.0), MUTED);
            }
            return;
        }
        let id = Id::unique("clip-list-scrolled");
        let last: Option<Option<String>> = ui.data(|d| d.get_temp(id));
        let mut scroll = egui::ScrollArea::vertical().id_salt("clip-list").auto_shrink(false);
        // First shown: open at the current event (or the newest), at once.
        if last.is_none() {
            let i = current.as_ref().and_then(|c| (0..n).position(|k| &at(k).id == c)).unwrap_or(if newest_first { 0 } else { n.saturating_sub(1) });
            scroll = scroll.vertical_scroll_offset((i.saturating_sub(1)) as f32 * 90.0);
        }
        // Later, when the current event changes, it's brought into view only if it's out of view, and only as far as
        // needed: a clicked row is already in view, so the list stays still under the pointer. When the playhead merely
        // leaves an event (24/7 footage between two) the list stays where it is.
        let reveal = last.is_some() && current.is_some() && last.as_ref() != Some(&current);
        if last.as_ref() != Some(&current) {
            ui.data_mut(|d| d.insert_temp(id, current.clone()));
        }
        let mut play = None;
        scroll.show(ui, |ui| {
            ui.add_space(6.0);
            for e in (0..n).map(at) {
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 90.0), Sense::hover());
                let rr = Rect::from_min_max(Pos2::new(r.left() + 6.0, r.top() + 1.0), Pos2::new(r.right() - 6.0, r.bottom() - 1.0));
                let is_current = current.as_deref() == Some(e.id.as_str());
                if reveal && is_current && !ui.clip_rect().contains_rect(rr) {
                    ui.scroll_to_rect(rr, None);
                }
                if ui.is_rect_visible(rr) && crate::events::event_row(ui, m, e, None, rr, is_current) {
                    play = Some(e.clone());
                }
            }
            ui.add_space(16.0);
        });
        if let Some(e) = play {
            self.ctl.play_event(e);
        }
    }
}


/// A labelled menu row's title: an 18 px muted icon (in the menu items' icon column), then the 12 px muted text.
fn icon_label(ui: &mut Ui, icon: Icon, s: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    icons::paint_at(ui.painter(), icon, Pos2::new(r.left() + 13.0, r.center().y), 18.0, MUTED);
    text(ui, Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, s, font(12.0), MUTED);
}

/// A menu row with an icon; returns clicked.
fn menu_icon_item(ui: &mut Ui, icon: Icon, label: &str, id: Id) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    let resp = click(ui, r, id);
    ui.painter().rect_filled(r, 8, hover_tint(&resp));
    icons::paint_at(ui.painter(), icon, Pos2::new(r.left() + 13.0, r.center().y), 18.0, if icon == Icon::Record { LIVE_RED } else { TEXT });
    text(ui, Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, label, font(14.0), TEXT);
    resp.clicked()
}

fn stat_line(ui: &mut Ui, label: &str, value: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 17.0), Sense::hover());
    text(ui, Pos2::new(r.left(), r.center().y), Align2::LEFT_CENTER, label, font(12.0), white(0x99));
    text_clipped(ui, Pos2::new(r.left() + 110.0, r.center().y), Align2::LEFT_CENTER, value, font(12.0), Color32::WHITE, r.width() - 110.0);
}

fn graph(ui: &mut Ui, label: &str, value: &str, data: &[f32], count: usize, color: Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    text(ui, Pos2::new(r.left(), r.center().y), Align2::LEFT_CENTER, label, font(11.0), white(0x99));
    text(ui, Pos2::new(r.right(), r.center().y), Align2::RIGHT_CENTER, value, bold(11.0), color);
    let (g, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    sparkline(ui, g, data, count, color);
}

fn hint_pill(ui: &Ui, s: &str, center: Pos2) {
    let w = text_width(ui, s, font(12.5)) + 44.0;
    let r = Rect::from_center_size(center, Vec2::new(w, 28.0));
    ui.painter().rect_filled(r, 14, Color32::from_rgba_unmultiplied(0x15, 0x18, 0x1E, 0xE0));
    ui.painter().rect_stroke(r, 14, Stroke::new(1.0, white(0x33)), StrokeKind::Inside);
    if s.starts_with("Still") {
        let b = Rect::from_center_size(Pos2::new(r.left() + 18.0, r.center().y), Vec2::splat(12.0));
        ui.painter().rect_filled(b, 3, alpha(ACCENT, 0.18));
        let p = ui.painter().with_clip_rect(b);
        let mut gx = b.left() - 12.0;
        while gx < b.right() {
            p.line_segment([Pos2::new(gx, b.bottom()), Pos2::new(gx + 12.0, b.top())], Stroke::new(1.2, alpha(ACCENT, 0.8)));
            gx += 4.0;
        }
    } else {
        ui.painter().circle_filled(Pos2::new(r.left() + 18.0, r.center().y), 3.5, LIVE_RED);
    }
    text(ui, Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, s, font(12.5), white(0xE6));
}

fn route_label(route: &str) -> &'static str { match route { "local" => "Local", "relay" => "Relay", _ => "Remote" } }

/// The route half's width: icon only when tiny, else icon and label.
fn route_half_width(ui: &Ui, route: &str, icon_only: bool) -> f32 {
    if icon_only { 38.0 } else { 33.0 + text_width(ui, route_label(route), bold(13.0)) + 14.0 }
}

/// The right half of the player's top pill: Local (same network as the HomeBase: neon green) or over the internet
/// (neon blue; "Relay" when through a eufy relay), filled with its colour, a line of it parting it from the name. No
/// border or rounding of its own: the pill's round end is its corner.
fn route_half(ui: &Ui, r: Rect, corners: egui::CornerRadius, route: &str, icon_only: bool) -> egui::Response {
    let local = route == "local";
    let tint = if local { Color32::from_rgb(0x39, 0xFF, 0x88) } else { Color32::from_rgb(0x3D, 0xC8, 0xFF) };
    let resp = click(ui, r, Id::unique("pl-route"));
    ui.painter().rect_filled(r, corners, alpha(tint, if resp.hovered() { 0.26 } else { 0.18 }));
    ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(1.0, r.height())), 0, alpha(tint, 0.45));
    let ic = if local { Icon::Home } else { Icon::Globe };
    icons::paint_at(ui.painter(), ic, Pos2::new(r.left() + 19.0, r.center().y), 18.0, tint);
    if !icon_only {
        text(ui, Pos2::new(r.left() + 33.0, r.center().y), Align2::LEFT_CENTER, route_label(route), bold(13.0), tint);
    }
    resp
}

/// The events list's foot: "See all events" (the Events page, this camera and day). Returns the list's bottom and
/// whether it was clicked.
fn see_all_foot(ui: &Ui, panel: Rect) -> (f32, bool) {
    let foot = Rect::from_min_max(Pos2::new(panel.left(), panel.bottom() - 48.0), panel.max);
    ui.painter().rect_filled(foot, 0, BG);
    ui.painter().rect_filled(Rect::from_min_size(foot.min, Vec2::new(foot.width(), 1.0)), 0, LINE);
    let label = "See all events";
    let w = text_width(ui, label, bold(13.0)) + 44.0;
    let b = Rect::from_center_size(foot.center() + Vec2::new(0.0, 0.5), Vec2::new(w, 32.0));
    let resp = click(ui, b, Id::unique("pl-see-all")).on_hover_text("This camera's events on the Events page");
    ui.painter().rect_filled(b, 16, if resp.hovered() { Color32::from_rgb(0x2A, 0x2F, 0x3A) } else { PANEL2 });
    text(ui, Pos2::new(b.left() + 16.0, b.center().y), Align2::LEFT_CENTER, label, bold(13.0), TEXT);
    icons::paint_at(ui.painter(), Icon::Right, Pos2::new(b.right() - 17.0, b.center().y), 14.0, MUTED);
    (foot.top(), resp.clicked())
}

/// The crosshair styles (Android's Crosshair.kt), drawn twice: a soft dark copy under it so it reads on any scene.
fn draw_mark(p: &egui::Painter, style: &str, c: Pos2, ink: Color32, scale: f32) {
    let w = 1.6;
    for (color, width) in [(black(0x8C), w + 2.0), (ink, w)] {
        let st = Stroke::new(width, color);
        let s = scale;
        match style {
            "RING" => {
                p.circle_stroke(c, 13.0 * s, st);
                p.circle_filled(c, if color == ink { 2.0 } else { 3.0 }, color);
            }
            "BRACKETS" => {
                let (h, l) = (15.0 * s, 6.0 * s);
                for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                    let corner = Pos2::new(c.x + sx * h, c.y + sy * h);
                    p.line_segment([corner, Pos2::new(corner.x - sx * l, corner.y)], st);
                    p.line_segment([corner, Pos2::new(corner.x, corner.y - sy * l)], st);
                }
                p.circle_filled(c, if color == ink { 1.8 } else { 2.8 }, color);
            }
            "CROSS" => {
                let (g, l) = (5.0 * s, 11.0 * s);
                p.line_segment([Pos2::new(c.x - g - l, c.y), Pos2::new(c.x - g, c.y)], st);
                p.line_segment([Pos2::new(c.x + g, c.y), Pos2::new(c.x + g + l, c.y)], st);
                p.line_segment([Pos2::new(c.x, c.y - g - l), Pos2::new(c.x, c.y - g)], st);
                p.line_segment([Pos2::new(c.x, c.y + g), Pos2::new(c.x, c.y + g + l)], st);
            }
            "RETICLE" => {
                let (r, t) = (15.0 * s, 6.0 * s);
                p.circle_stroke(c, r, st);
                p.line_segment([Pos2::new(c.x - r, c.y), Pos2::new(c.x - r + t, c.y)], st);
                p.line_segment([Pos2::new(c.x + r - t, c.y), Pos2::new(c.x + r, c.y)], st);
                p.line_segment([Pos2::new(c.x, c.y - r), Pos2::new(c.x, c.y - r + t)], st);
                p.line_segment([Pos2::new(c.x, c.y + r - t), Pos2::new(c.x, c.y + r)], st);
                p.circle_filled(c, if color == ink { 1.5 } else { 2.5 }, color);
            }
            _ => {}
        }
    }
}

trait DayNum {
    fn num_days_from_ce_i64(&self) -> i64;
}
impl DayNum for chrono::NaiveDate {
    fn num_days_from_ce_i64(&self) -> i64 { chrono::Datelike::num_days_from_ce(self) as i64 }
}

/// A preset's picture in `r`, cropped to fill it: only the PTZ lens. The S4 saves both lenses stacked (wide on top,
/// PTZ below), so a stacked picture shows its bottom half; any other picture is the PTZ lens already.
fn paint_ptz_lens(ui: &Ui, tex: &egui::TextureHandle, r: Rect, radius: egui::CornerRadius) {
    let [w, h] = tex.resolution();
    let (w, h) = (w as f32, h.max(1) as f32);
    let (y0, ph) = if crate::video::stacked(w as u32, h as u32) { (0.5, h / 2.0) } else { (0.0, h) };
    let (ia, ra) = (w / ph, r.width() / r.height().max(1.0));
    let span = 1.0 - y0;
    let uv = if ia > ra {
        let f = ra / ia;
        Rect::from_min_max(Pos2::new((1.0 - f) / 2.0, y0), Pos2::new((1.0 + f) / 2.0, 1.0))
    } else {
        let f = ia / ra;
        let mid = y0 + span / 2.0;
        Rect::from_min_max(Pos2::new(0.0, mid - span * f / 2.0), Pos2::new(1.0, mid + span * f / 2.0))
    };
    ui.painter().add(egui::epaint::RectShape::filled(r, radius, Color32::WHITE).with_texture(tex.id(), uv));
}
