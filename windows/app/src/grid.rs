//! Live from several cameras at once: up to four tiles (one live stream each, the session-per-live design; sound
//! off), in one column when the window is narrow and two when it's wide. A click on a tile opens that camera's player
//! (the grid's streams stop first: one live stream per camera). Which cameras: the ones picked here (kept), else the
//! first cameras that are on, in the home screen's order.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use eufy_core::{CameraState, Device};
use eufy_media::{Phase, StreamPlayer};

use crate::app::{Media, Nav};
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::theme::*;
use crate::video::VideoView;
use crate::widgets::*;

/// At most this many live streams at once.
pub const MAX_TILES: usize = 4;

struct Tile {
    sn: String,
    name: String,
    player: StreamPlayer,
    view: VideoView,
    /// Restarts after a failure, and when the next one may go.
    retries: u32,
    retry_at: Option<Instant>,
}

pub struct GridScreen {
    tiles: Vec<Tile>,
    gpu: Arc<eufy_media::Gpu>,
    renderer: Arc<eufy_media::VideoRenderer>,
    repaint: Arc<dyn Fn() + Send + Sync>,
    picker: Option<u64>,
    paused: bool,
}

/// The cameras that can show live (on), in the home screen's order.
fn live_cameras(m: &Model) -> Vec<Device> {
    let order = m.settings.camera_order();
    let mut v: Vec<Device> = m.home.cameras.iter().filter(|d| d.state() == CameraState::On).cloned().collect();
    v.sort_by_key(|d| (order.iter().position(|s| s == &d.sn).unwrap_or(usize::MAX), d.name.to_lowercase()));
    v
}

/// The grid's cameras: the picked ones still on (in the picked order), else the first that are on; at most 4.
fn chosen(m: &Model) -> Vec<Device> {
    let on = live_cameras(m);
    let picked = m.settings.grid_cameras();
    let mut v: Vec<Device> = picked.iter().filter_map(|sn| on.iter().find(|d| &d.sn == sn).cloned()).collect();
    if picked.is_empty() {
        v = on;
    }
    v.truncate(MAX_TILES);
    v
}

impl GridScreen {
    /// The camera picker is up: Esc closes it (not also the grid).
    pub fn picker_open(&self) -> bool { self.picker.is_some() }

    pub fn new(m: &mut Model, media: &Media) -> GridScreen {
        let mut g = GridScreen { tiles: Vec::new(), gpu: media.gpu.clone(), renderer: media.renderer.clone(), repaint: media.repaint.clone(), picker: None, paused: false };
        g.rebuild(m);
        m.player_open.store(true, std::sync::atomic::Ordering::Relaxed);
        g
    }

    fn start(m: &Model, t: &Tile) {
        // The S4 sends the lens chosen for it (the tile shows it as the player would).
        let (b, sn, lens) = (m.backend.clone(), t.sn.clone(), eufy_core::Lens::from_id(&m.settings.lens(&t.sn)));
        t.player.play(1, None, move |sink| b.live(&sn, sink, false, lens));
    }

    /// (Re)open the tiles for the chosen cameras, keeping the streams of those that stay.
    fn rebuild(&mut self, m: &Model) {
        let want = chosen(m);
        let mut old = std::mem::take(&mut self.tiles);
        for d in want {
            if let Some(i) = old.iter().position(|t| t.sn == d.sn) {
                self.tiles.push(old.remove(i));
                continue;
            }
            let player = StreamPlayer::new(self.gpu.clone());
            player.set_muted(true);
            player.set_volume(0.0);
            let rp = self.repaint.clone();
            player.set_frame_callback(Some(Box::new(move || rp())));
            let view = VideoView::new(player.clone(), self.renderer.clone());
            let t = Tile { sn: d.sn.clone(), name: d.name.clone(), player, view, retries: 0, retry_at: None };
            if !self.paused {
                Self::start(m, &t);
            }
            self.tiles.push(t);
        }
        for t in old {
            t.player.set_frame_callback(None);
            t.player.stop();
        }
    }

    /// Stop every stream (leaving the grid).
    pub fn close(&mut self, m: &mut Model) {
        for t in self.tiles.drain(..) {
            t.player.set_frame_callback(None);
            t.player.stop();
        }
        m.player_open.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Minimised: stop streaming; back in front: start again.
    pub fn on_background(&mut self) {
        self.paused = true;
        for t in &self.tiles {
            t.player.stop();
        }
    }

    pub fn on_foreground(&mut self, m: &mut Model) {
        if !self.paused {
            return;
        }
        self.paused = false;
        for t in &mut self.tiles {
            t.retries = 0;
            t.retry_at = None;
            Self::start(m, t);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model) -> Option<Nav> {
        let mut nav = None;
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, Color32::BLACK);
        // Header: back, the title, the camera picker.
        let hr = Rect::from_min_size(full.min, Vec2::new(full.width(), 56.0));
        ui.painter().rect_filled(hr, 0, BG);
        if icon_button(ui, Pos2::new(hr.left() + 28.0, hr.center().y), 40.0, Icon::Back, 22.0, TEXT, Id::unique("grid-back"), true).on_hover_text("Back (Esc)").clicked() {
            nav = Some(Nav::Back);
        }
        text(ui, Pos2::new(hr.left() + 56.0, hr.center().y), Align2::LEFT_CENTER, "Live", bold(18.0), TEXT);
        let all = live_cameras(m);
        let pick_c = Pos2::new(hr.right() - 28.0, hr.center().y);
        if all.len() > 1 && icon_button(ui, pick_c, 40.0, Icon::Cams, 20.0, TEXT, Id::unique("grid-pick"), true).on_hover_text("Choose the cameras").clicked() {
            self.picker = if self.picker.is_some() { None } else { Some(ui.ctx().cumulative_pass_nr()) };
        }
        let n = self.tiles.len();
        text(ui, Pos2::new(pick_c.x - 30.0, hr.center().y), Align2::RIGHT_CENTER, format!("{n} of {} on", all.len()), font(13.0), MUTED);

        // The tiles.
        let area = Rect::from_min_max(Pos2::new(full.left() + 6.0, hr.bottom() + 6.0), Pos2::new(full.right() - 6.0, full.bottom() - 6.0));
        if n == 0 {
            text(ui, area.center(), Align2::CENTER_CENTER, "No camera is on.", font(15.0), MUTED);
        }
        let cols = if n >= 2 && area.width() >= 700.0 { 2 } else { 1 };
        let rows = n.div_ceil(cols).max(1);
        let gap = 6.0;
        let cw = (area.width() - gap * (cols as f32 - 1.0)) / cols as f32;
        let ch = (area.height() - gap * (rows as f32 - 1.0)) / rows as f32;
        let mut open = None;
        for (i, t) in self.tiles.iter_mut().enumerate() {
            let (c, r) = (i % cols, i / cols);
            let rect = Rect::from_min_size(Pos2::new(area.left() + c as f32 * (cw + gap), area.top() + r as f32 * (ch + gap)), Vec2::new(cw, ch));
            let st = t.player.state();
            // Restart a tile whose stream failed (a few times, spaced out).
            if !self.paused && matches!(st.phase, Phase::Error | Phase::Ended) {
                match t.retry_at {
                    None if t.retries < 5 => t.retry_at = Some(Instant::now() + Duration::from_secs(2u64 << t.retries.min(3))),
                    Some(at) if Instant::now() >= at => {
                        t.retry_at = None;
                        t.retries += 1;
                        Self::start(m, t);
                    }
                    _ => {}
                }
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            } else if st.phase == Phase::Playing {
                t.retries = 0;
            }
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(("grid-tile", i)));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            let lens = m.settings.lens(&t.sn);
            let vo = t.view.show(&mut child, rect, st.width, st.height, &lens, false);
            // The name sits on the picture (or the tile, before there is one).
            let corner = if st.width > 0 { vo.picture.min.max(rect.min) } else { rect.min };
            let resp = click(ui, rect, Id::unique(("grid-open", t.sn.as_str()))).on_hover_text(format!("Open {}", t.name));
            if resp.hovered() {
                ui.painter().rect_stroke(rect, 0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
            }
            // Name and state.
            let label = match st.phase {
                Phase::Playing => None,
                Phase::Error | Phase::Ended => Some(st.error.clone().map(|e| format!("Reconnecting… ({e})")).unwrap_or_else(|| "Reconnecting…".into())),
                _ => Some("Connecting…".to_string()),
            };
            let nw = text_width(ui, &t.name, bold(13.0)).min(rect.width() - 30.0) + 20.0;
            let pill = Rect::from_min_size(corner + Vec2::new(8.0, 8.0), Vec2::new(nw, 26.0));
            ui.painter().rect_filled(pill, 13, black(0x8C));
            text_clipped(ui, Pos2::new(pill.left() + 10.0, pill.center().y), Align2::LEFT_CENTER, &t.name, bold(13.0), Color32::WHITE, nw - 20.0);
            if let Some(l) = label {
                if st.phase != Phase::Playing || st.width == 0 {
                    spinner(ui, rect.center() - Vec2::new(0.0, 12.0), 9.0, white(0xCC), 2.5);
                }
                text_clipped(ui, rect.center() + Vec2::new(0.0, 16.0), Align2::CENTER_CENTER, &l, font(12.5), white(0xCC), rect.width() - 20.0);
            }
            if resp.clicked() {
                open = Some(t.sn.clone());
            }
        }
        if let Some(sn) = open {
            nav = Some(Nav::Player { sn, tab: "live", event: None });
        }

        // The picker: which cameras (at most 4).
        if let Some(opened) = self.picker {
            let mut picked: Vec<String> = self.tiles.iter().map(|t| t.sn.clone()).collect();
            let mut changed = false;
            let (_, close) = popup(ui, Id::unique("grid-picker"), Pos2::new(hr.right() - 8.0, hr.bottom()), Align2::RIGHT_TOP, 260.0, opened, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(format!("Show live (up to {MAX_TILES})")).font(font(12.0)).color(MUTED)).selectable(false));
                for d in &all {
                    let on = picked.contains(&d.sn);
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
                    let full_up = !on && picked.len() >= MAX_TILES;
                    let resp = click_enabled(ui, r, Id::unique(("grid-cam", d.sn.as_str())), !full_up);
                    ui.painter().rect_filled(r, 8, hover_tint(&resp));
                    let bx = Rect::from_center_size(Pos2::new(r.left() + 14.0, r.center().y), Vec2::splat(16.0));
                    ui.painter().rect_filled(bx, 4, if on { ACCENT } else { PANEL2 });
                    ui.painter().rect_stroke(bx, 4, Stroke::new(1.0, LINE), StrokeKind::Inside);
                    if on {
                        icons::paint_at(ui.painter(), Icon::Check, bx.center(), 13.0, Color32::WHITE);
                    }
                    text_clipped(ui, Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, &d.name, font(14.0), if full_up { MUTED } else { TEXT }, r.width() - 40.0);
                    if resp.clicked() {
                        if on { picked.retain(|s| s != &d.sn) } else { picked.push(d.sn.clone()) }
                        changed = true;
                    }
                }
            });
            if changed {
                m.settings.set_grid_cameras(&picked);
                self.rebuild(m);
            }
            if close {
                self.picker = None;
            }
        }
        nav
    }
}
