//! Live from several cameras at once: up to eight cameras (one live stream each, the session-per-live design; sound
//! off), placed by [`crate::grid_layout`] (best fit for each picture's shape, PTZ cameras in their own big block). A tile's
//! right-click menu opens that camera's player (the grid's streams stop first: one live stream per camera). Which
//! cameras: the ones picked here (kept), else the first cameras that are on, in the home screen's order.
//!
//! The mouse wheel zooms a tile's picture (around the cursor) and a drag pans it; at the widest zoom a drag picks the
//! tile up and moves it (dropped on another tile, the two change places; a small tile dropped on a big one takes its
//! place in the big block, and the big one goes where the small one was). A dual-lens camera (the S4) can be shown as
//! two tiles, one per lens, from its one stream (the stacked frame, cropped). The order and the lens split are a
//! working layout: "Save layout" keeps it for next time, "Reset" goes back to the default.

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
pub const MAX_TILES: usize = 8;
/// Restarts in a row before a tile stops trying (a click tries again).
const MAX_RETRIES: u32 = 5;
/// A start with no picture by then is restarted (it counts as a retry).
const START_DEADLINE: Duration = Duration::from_secs(15);

/// One camera's live stream (shared by both tiles of a camera whose lenses are shown apart).
struct Stream {
    sn: String,
    player: StreamPlayer,
    /// The lens asked for ("both" while its lenses are shown apart: the stacked frame has both).
    lens: String,
    /// Restarts after a failure, and when the next one may go.
    retries: u32,
    retry_at: Option<Instant>,
    /// When the stream was last started (for the start deadline).
    started: Option<Instant>,
    /// Out of retries: it waits for a click.
    given_up: bool,
}

struct Tile {
    /// "SN", or "SN:wide" / "SN:ptz" for one lens of a dual-lens camera.
    key: String,
    sn: String,
    name: String,
    /// The lens shown on its own (None: the camera's picture as chosen in its player).
    part: Option<&'static str>,
    /// A PTZ picture (its shape is guessed taller before the first frame).
    ptz: bool,
    /// Placed in the big block by the layout (PTZ tiles, unless the user moved another tile there).
    big: bool,
    /// A dual-lens camera (its lenses can be shown apart).
    dual: bool,
    view: VideoView,
}

/// A tile being moved: which, and where it was picked up (relative to its cell's corner).
struct Drag {
    key: String,
    grab: Vec2,
}

pub struct GridScreen {
    streams: Vec<Stream>,
    tiles: Vec<Tile>,
    /// The working layout: tile keys in order (see [`Tile::key`]).
    order: Vec<String>,
    /// The working layout's tiles in the big block; None: the PTZ tiles (the default).
    big: Option<Vec<String>>,
    gpu: Arc<eufy_media::Gpu>,
    renderer: Arc<eufy_media::VideoRenderer>,
    repaint: Arc<dyn Fn() + Send + Sync>,
    picker: Option<u64>,
    paused: bool,
    /// The last layout and what it was worked out for (area, shapes, PTZ flags), and which arrangement won (kept while
    /// the window is resized, unless another is clearly better).
    layout: Option<(Rect, Vec<f32>, Vec<bool>, Vec<Rect>, usize)>,
    drag: Option<Drag>,
    /// A tile's right-click menu: its key, where, and the frame it opened on.
    menu: Option<(String, Pos2, u64)>,
    /// A note at the bottom (and, after a reset, the layout it replaced: the note offers to undo).
    note: Option<(String, Instant, Option<Undo>)>,
}

/// What a reset replaced: the working order and big block, and the saved ones.
#[derive(Clone)]
struct Undo {
    order: Vec<String>,
    big: Option<Vec<String>>,
    stored: Vec<String>,
    stored_big: Vec<String>,
}

/// The cameras that can show live (on), in the home screen's order.
fn live_cameras(m: &Model) -> Vec<Device> {
    let order = m.settings.camera_order();
    let mut v: Vec<Device> = m.home.cameras.iter().filter(|d| d.state() == CameraState::On).cloned().collect();
    v.sort_by_key(|d| (order.iter().position(|s| s == &d.sn).unwrap_or(usize::MAX), d.name.to_lowercase()));
    v
}

/// The grid's cameras: the picked ones still on (in the picked order), else the first that are on; at most MAX_TILES.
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

fn sn_of(key: &str) -> &str { key.split(':').next().unwrap_or(key) }

fn part_of(key: &str) -> Option<&'static str> {
    match key.split_once(':').map(|x| x.1) {
        Some("wide") => Some("wide"),
        Some("ptz") => Some("ptz"),
        _ => None,
    }
}

/// The S4 (T8172): two lenses, both in one stacked frame.
fn is_dual(d: &Device) -> bool { d.dual_lens() }

/// The default layout: each camera whole, in the cameras' order.
fn default_order(cams: &[Device]) -> Vec<String> { cams.iter().map(|d| d.sn.clone()).collect() }

/// `from` (a saved or working layout) fitted to these cameras: those gone are dropped, a camera listed both whole and
/// apart is kept as first listed, a lens listed without its other one gets it next to it, and cameras not listed are
/// added whole at the end.
fn layout_for(cams: &[Device], from: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in from {
        let sn = sn_of(k);
        let Some(d) = cams.iter().find(|d| d.sn == sn) else { continue };
        let listed = |out: &Vec<String>| out.iter().any(|o| sn_of(o) == sn);
        match part_of(k).filter(|_| is_dual(d)) {
            Some(_) if out.iter().any(|o| o == sn) || out.contains(k) => {}
            Some(_) => out.push(k.clone()),
            None if listed(&out) => {}
            None => out.push(sn.to_string()),
        }
    }
    let mut i = 0;
    while i < out.len() {
        if let Some(p) = part_of(&out[i]) {
            let other = format!("{}:{}", sn_of(&out[i]), if p == "wide" { "ptz" } else { "wide" });
            if !out.contains(&other) {
                out.insert(i + 1, other);
            }
        }
        i += 1;
    }
    for d in cams {
        if !out.iter().any(|o| sn_of(o) == d.sn) {
            out.push(d.sn.clone());
        }
    }
    out
}

/// A small text button for the header; returns clicked.
fn pill(ui: &Ui, right: f32, cy: f32, label: &str, enabled: bool, id: Id) -> (bool, f32) {
    let w = text_width(ui, label, bold(12.5)) + 24.0;
    let r = Rect::from_min_size(Pos2::new(right - w, cy - 14.0), Vec2::new(w, 28.0));
    let resp = click_enabled(ui, r, id, enabled);
    ui.painter().rect_filled(r, 14, if enabled && resp.hovered() { LINE } else { PANEL2 });
    text(ui, r.center(), Align2::CENTER_CENTER, label, bold(12.5), if enabled { TEXT } else { MUTED });
    (resp.clicked(), r.left())
}

impl GridScreen {
    /// The camera picker (or a tile's menu) is up: Esc closes it (not also the grid).
    pub fn picker_open(&self) -> bool { self.picker.is_some() || self.menu.is_some() }

    pub fn new(m: &mut Model, media: &Media) -> GridScreen {
        let mut g = GridScreen {
            streams: Vec::new(),
            tiles: Vec::new(),
            order: m.settings.grid_layout(),
            big: Some(m.settings.grid_big()).filter(|b| !b.is_empty()),
            gpu: media.gpu.clone(),
            renderer: media.renderer.clone(),
            repaint: media.repaint.clone(),
            picker: None,
            paused: false,
            layout: None,
            drag: None,
            menu: None,
            note: None,
        };
        g.rebuild(m);
        m.player_open.store(true, std::sync::atomic::Ordering::Relaxed);
        g
    }

    fn start(m: &Model, s: &mut Stream) {
        // The S4 sends the lens chosen for it (the tile shows it as the player would), or both while apart here.
        let (b, sn, lens) = (m.backend.clone(), s.sn.clone(), eufy_core::Lens::from_id(&s.lens));
        s.started = Some(Instant::now());
        s.player.play(1, None, move |sink| b.live(&sn, sink, false, lens));
    }

    /// (Re)open the streams and tiles for the chosen cameras and the working layout, keeping what stays.
    fn rebuild(&mut self, m: &Model) {
        let cams = chosen(m);
        self.order = layout_for(&cams, &self.order);
        let mut old = std::mem::take(&mut self.streams);
        for d in &cams {
            let apart = self.order.iter().any(|k| sn_of(k) == d.sn && part_of(k).is_some());
            let lens = if apart { "both".to_string() } else { m.settings.lens(&d.sn) };
            if let Some(i) = old.iter().position(|s| s.sn == d.sn) {
                let mut s = old.remove(i);
                if s.lens != lens {
                    // Apart needs both lenses in the frame (and together, the camera's own choice again).
                    s.lens = lens;
                    s.retries = 0;
                    s.retry_at = None;
                    s.given_up = false;
                    if !self.paused {
                        Self::start(m, &mut s);
                    }
                }
                self.streams.push(s);
                continue;
            }
            let player = StreamPlayer::new(self.gpu.clone());
            player.set_muted(true);
            player.set_volume(0.0);
            let rp = self.repaint.clone();
            player.set_frame_callback(Some(Box::new(move || rp())));
            let mut s = Stream { sn: d.sn.clone(), player, lens, retries: 0, retry_at: None, started: None, given_up: false };
            if !self.paused {
                Self::start(m, &mut s);
            }
            self.streams.push(s);
        }
        for s in old {
            s.player.set_frame_callback(None);
            s.player.stop();
        }
        let mut old = std::mem::take(&mut self.tiles);
        for k in &self.order {
            if let Some(i) = old.iter().position(|t| &t.key == k) {
                let mut t = old.remove(i);
                t.big = self.big.as_ref().map(|b| b.contains(k)).unwrap_or(t.ptz);
                self.tiles.push(t);
                continue;
            }
            let sn = sn_of(k);
            let (Some(d), Some(s)) = (cams.iter().find(|d| d.sn == sn), self.streams.iter().find(|s| s.sn == sn)) else { continue };
            let part = part_of(k);
            let name = match part {
                Some("wide") => format!("{} (Fixed)", d.name),
                Some(_) => format!("{} (PTZ)", d.name),
                None => d.name.clone(),
            };
            let ptz = match part { Some(p) => p == "ptz", None => d.has_ptz() };
            let view = VideoView::new(s.player.clone(), self.renderer.clone());
            let big = self.big.as_ref().map(|b| b.contains(k)).unwrap_or(ptz);
            self.tiles.push(Tile { key: k.clone(), sn: sn.to_string(), name, part, ptz, big, dual: is_dual(d), view });
        }
    }

    /// Show a dual-lens camera's lenses as two tiles, or as one again.
    fn toggle_apart(&mut self, m: &Model, sn: &str) {
        let Some(i) = self.order.iter().position(|k| sn_of(k) == sn) else { return };
        // The big block follows: a camera there whole has its PTZ lens there apart, and either lens there brings it
        // back whole.
        if let Some(big) = self.big.as_mut() {
            let was = big.iter().any(|k| sn_of(k) == sn);
            big.retain(|k| sn_of(k) != sn);
            if was {
                big.push(if part_of(&self.order[i]).is_some() { sn.to_string() } else { format!("{sn}:ptz") });
            }
        }
        if part_of(&self.order[i]).is_some() {
            self.order[i] = sn.to_string();
            let mut j = i + 1;
            while j < self.order.len() {
                if sn_of(&self.order[j]) == sn { self.order.remove(j); } else { j += 1; }
            }
        } else {
            let _ = self.order.splice(i..=i, [format!("{sn}:wide"), format!("{sn}:ptz")]);
        }
        self.drag = None;
        self.rebuild(m);
    }

    /// Stop every stream (leaving the grid).
    pub fn close(&mut self, m: &mut Model) {
        self.tiles.clear();
        for s in self.streams.drain(..) {
            s.player.set_frame_callback(None);
            s.player.stop();
        }
        m.player_open.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Minimised: stop streaming; back in front: start again.
    pub fn on_background(&mut self) {
        self.paused = true;
        for s in &self.streams {
            s.player.stop();
        }
    }

    pub fn on_foreground(&mut self, m: &mut Model) {
        if !self.paused {
            return;
        }
        self.paused = false;
        for s in &mut self.streams {
            s.retries = 0;
            s.retry_at = None;
            s.given_up = false;
            Self::start(m, s);
        }
    }

    /// Restart a stream that failed (a few times, spaced out), or that still has no picture 15 s after it started;
    /// once out of tries it waits for a click.
    fn keep_streams_up(&mut self, ui: &Ui, m: &Model) {
        let now = Instant::now();
        for s in &mut self.streams {
            let st = s.player.state();
            let failed = matches!(st.phase, Phase::Error | Phase::Ended);
            let stuck = st.phase == Phase::Connecting && s.started.is_some_and(|t| now >= t + START_DEADLINE);
            if !self.paused && !s.given_up && (failed || stuck) {
                match s.retry_at {
                    _ if s.retries >= MAX_RETRIES => {
                        s.given_up = true;
                        s.retry_at = None;
                        s.player.stop();
                    }
                    None if stuck => {
                        s.retries += 1;
                        Self::start(m, s);
                    }
                    None => s.retry_at = Some(now + Duration::from_secs(2u64 << s.retries.min(3))),
                    Some(at) if now >= at => {
                        s.retry_at = None;
                        s.retries += 1;
                        Self::start(m, s);
                    }
                    _ => {}
                }
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            } else if st.phase == Phase::Playing {
                s.retries = 0;
            } else if !self.paused && st.phase == Phase::Connecting {
                // Wake for the start deadline even if nothing else draws.
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model) -> Option<Nav> {
        let mut nav = None;
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, Color32::BLACK);
        // Header: back, the title; at the right the layout's buttons and the camera picker.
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
        let cams = chosen(m);
        let default = default_order(&cams);
        let stored = m.settings.grid_layout();
        let stored_big = m.settings.grid_big();
        let saved = layout_for(&cams, &stored);
        let big_now = self.big.clone().unwrap_or_default();
        let same_big = |a: &[String], b: &[String]| {
            let keep = |v: &[String]| { let mut v: Vec<String> = v.iter().filter(|k| self.order.contains(k)).cloned().collect(); v.sort(); v };
            keep(a) == keep(b)
        };
        let changed = self.order != saved || !same_big(&big_now, &stored_big);
        let can_reset = self.order != default || self.big.is_some() || !stored.is_empty() || !stored_big.is_empty();
        let save_c = Pos2::new(pick_c.x - 44.0, hr.center().y);
        let save = icon_button(ui, save_c, 40.0, Icon::Save, 19.0, TEXT, Id::unique("grid-save"), changed)
            .on_hover_text(if changed { "Save this layout" } else { "Layout saved" }).clicked();
        let reset_c = Pos2::new(save_c.x - 44.0, hr.center().y);
        let reset = icon_button(ui, reset_c, 40.0, Icon::Replay, 19.0, TEXT, Id::unique("grid-reset"), can_reset)
            .on_hover_text("Reset to the default layout").clicked();
        let x = reset_c.x - 20.0;
        let n = cams.len();
        text(ui, Pos2::new(x - 12.0, hr.center().y), Align2::RIGHT_CENTER, format!("{n} of {} on", all.len()), font(13.0), MUTED);
        if save {
            m.settings.set_grid_layout(&self.order);
            m.settings.set_grid_big(&big_now);
            self.note = Some(("Layout saved".into(), Instant::now(), None));
        }
        if reset {
            let undo = Undo { order: self.order.clone(), big: self.big.clone(), stored: stored.clone(), stored_big: stored_big.clone() };
            m.settings.set_grid_layout(&[]);
            m.settings.set_grid_big(&[]);
            self.order = default.clone();
            self.big = None;
            for t in &mut self.tiles {
                t.view.reset_zoom();
            }
            self.rebuild(m);
            self.note = Some(("Back to the default layout".into(), Instant::now(), Some(undo)));
        }

        // The tiles.
        let area = Rect::from_min_max(Pos2::new(full.left() + 6.0, hr.bottom() + 6.0), Pos2::new(full.right() - 6.0, full.bottom() - 6.0));
        if self.tiles.is_empty() {
            text(ui, area.center(), Align2::CENTER_CENTER, "No camera is on.", font(15.0), MUTED);
        }
        // Each tile's shape: its live picture's (remembered for next time), else as last seen, else a guess. One lens
        // of a stacked frame is half its height.
        let mut shapes = Vec::with_capacity(self.tiles.len());
        for t in &self.tiles {
            let st = self.streams.iter().find(|s| s.sn == t.sn).map(|s| s.player.state()).unwrap_or_default();
            let h = if t.part.is_some() && crate::video::stacked(st.width, st.height) { st.height / 2 } else { st.height };
            let live = (st.width > 0 && h > 0).then(|| st.width as f32 / h as f32);
            if let Some(a) = live {
                if m.settings.grid_shape(&t.key).is_none_or(|old| (old - a).abs() / old > 0.03) {
                    m.settings.set_grid_shape(&t.key, a);
                }
            }
            // Until a picture comes: the S4's two lenses stacked, anything else 16:9.
            let guess = if t.part.is_some() || !t.dual { 16.0 / 9.0 } else { 1280.0 / 1440.0 };
            shapes.push(live.or_else(|| m.settings.grid_shape(&t.key)).unwrap_or(guess));
        }
        let ptz: Vec<bool> = self.tiles.iter().map(|t| t.big).collect();
        let same_tiles = |s: &[f32], p: &[bool]| *p == ptz && s.len() == shapes.len() && s.iter().zip(&shapes).all(|(x, y)| (x - y).abs() / x < 0.03);
        let fresh = self.layout.as_ref().is_some_and(|(a, s, p, _, _)| *a == area && same_tiles(s, p));
        if !fresh {
            let prev = self.layout.as_ref().filter(|(_, s, p, _, _)| same_tiles(s, p)).map(|l| l.4);
            let (cells, won) = crate::grid_layout::arrange_keeping(&shapes, &ptz, area, 6.0, prev);
            self.layout = Some((area, shapes, ptz, cells, won));
        }
        let cells = self.layout.as_ref().map(|l| l.3.clone()).unwrap_or_default();
        self.keep_streams_up(ui, m);

        // The tile being moved is drawn last (on top), lifted, under the pointer.
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let dragging = self.drag.as_ref().and_then(|d| self.tiles.iter().position(|t| t.key == d.key));
        let target = dragging.and_then(|i| {
            let p = pointer?;
            (0..self.tiles.len()).find(|&j| j != i && cells.get(j).is_some_and(|c| c.contains(p)))
        });
        let mut draw_order: Vec<usize> = (0..self.tiles.len()).filter(|&i| Some(i) != dragging).collect();
        draw_order.extend(dragging);
        let mut retry = None;
        let mut drop_on: Option<(usize, Option<usize>)> = None;
        let mut toggle = None;
        let pass = ui.ctx().cumulative_pass_nr();
        for i in draw_order {
            let Some(&cell) = cells.get(i) else { continue };
            let t = &mut self.tiles[i];
            let Some(s) = self.streams.iter().find(|s| s.sn == t.sn) else { continue };
            let st = s.player.state();
            let lifted = Some(i) == dragging;
            let rect = match (lifted, &self.drag, pointer) {
                (true, Some(d), Some(p)) => {
                    // Where it's held, a little larger, with a shadow; its place shows as an empty slot.
                    ui.painter().rect_filled(cell, 6, PANEL);
                    ui.painter().rect_stroke(cell, 6, Stroke::new(1.0, LINE), StrokeKind::Inside);
                    let r = Rect::from_min_size(p - d.grab, cell.size());
                    let r = Rect::from_center_size(r.center(), r.size() * 1.03);
                    ui.painter().add(egui::epaint::Shadow { offset: [0, 10], blur: 28, spread: 0, color: black(0xA0) }.as_shape(r, 6));
                    r
                }
                _ => cell,
            };
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(("grid-tile", t.key.as_str())));
            child.set_clip_rect(if lifted { rect } else { rect.intersect(ui.clip_rect()) });
            let lens = t.part.map(str::to_string).unwrap_or_else(|| m.settings.lens(&t.sn));
            let vo = t.view.show(&mut child, rect, st.width, st.height, &lens, true);
            let resp = &vo.response;
            // At the widest zoom a drag moves the tile; zoomed in, the picture pans (the view does that).
            if resp.drag_started() && !t.view.zoomed() && self.drag.is_none() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(p);
                    self.drag = Some(Drag { key: t.key.clone(), grab: origin - cell.min });
                }
            }
            if lifted && resp.drag_stopped() {
                drop_on = Some((i, target));
            }
            if lifted {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if resp.hovered() && !t.view.zoomed() && self.drag.is_none() {
                ui.ctx().set_cursor_icon(if s.given_up { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Grab });
            }
            if Some(i) == target {
                ui.painter().rect_stroke(cell, 6, Stroke::new(2.0, white(0xB0)), StrokeKind::Inside);
            }
            // The name sits on the picture (or the tile, before there is one).
            let corner = if st.width > 0 { vo.picture.min.max(rect.min) } else { rect.min };
            let label = match st.phase {
                _ if s.given_up => Some("Not connecting · click to retry".to_string()),
                Phase::Playing => None,
                Phase::Error | Phase::Ended => Some(st.error.clone().map(|e| format!("Reconnecting… ({e})")).unwrap_or_else(|| "Reconnecting…".into())),
                _ => Some("Connecting…".to_string()),
            };
            let nw = text_width(ui, &t.name, bold(13.0)).min(rect.width() - 30.0) + 20.0;
            let pill_r = Rect::from_min_size(corner + Vec2::new(8.0, 8.0), Vec2::new(nw, 26.0));
            ui.painter().rect_filled(pill_r, 13, black(0x8C));
            text_clipped(ui, Pos2::new(pill_r.left() + 10.0, pill_r.center().y), Align2::LEFT_CENTER, &t.name, bold(13.0), Color32::WHITE, nw - 20.0);
            if let Some(l) = label {
                if !s.given_up && (st.phase != Phase::Playing || st.width == 0) {
                    spinner(ui, rect.center() - Vec2::new(0.0, 12.0), 9.0, white(0xCC), 2.5);
                }
                text_clipped(ui, rect.center() + Vec2::new(0.0, 16.0), Align2::CENTER_CENTER, &l, font(12.5), white(0xCC), rect.width() - 20.0);
            }
            // A dual-lens camera: a button (on hover) to show its lenses apart, or together again.
            let mut on_button = false;
            if t.dual && self.drag.is_none() && ui.rect_contains_pointer(rect) {
                let apart = t.part.is_some();
                // Together: a closed lock; apart: an open one.
                let b = glass_button(ui, Pos2::new(rect.right() - 24.0, rect.top() + 24.0), 32.0, if apart { Icon::Unlock } else { Icon::Lock }, 17.0, Id::unique(("grid-lens", t.key.as_str())))
                    .on_hover_text(if apart { "Show the lenses together" } else { "Show the lenses apart (Fixed and PTZ tiles)" });
                on_button = b.hovered();
                if b.clicked() {
                    toggle = Some(t.sn.clone());
                }
            }
            if !lifted && !on_button && self.drag.is_none() && s.given_up {
                let _ = resp.clone().on_hover_text("Try again");
            }
            if resp.secondary_clicked() {
                self.menu = resp.interact_pointer_pos().map(|p| (t.key.clone(), p, pass));
            }
            // (A click only retries a tile that gave up; the right-click menu opens the camera.)
            if resp.clicked() && !lifted && s.given_up {
                retry = Some(t.sn.clone());
            }
        }
        // A drag that ended (dropped on a tile: the two change places; between the big block and the rest, the
        // big place stays where it was and the tile dropped there becomes big).
        if let Some((i, j)) = drop_on {
            if let Some(j) = j {
                if self.tiles[i].big != self.tiles[j].big {
                    let (a, b) = (self.tiles[i].big, self.tiles[j].big);
                    self.tiles[i].big = b;
                    self.tiles[j].big = a;
                    self.big = Some(self.tiles.iter().filter(|t| t.big).map(|t| t.key.clone()).collect());
                }
                self.tiles.swap(i, j);
                self.order.swap(i, j);
            }
            self.drag = None;
        }
        if self.drag.is_some() && !ui.input(|i| i.pointer.any_down()) {
            self.drag = None;
        }
        if let Some(sn) = retry {
            // Out of tries: the click starts it over (with its tries back).
            if let Some(s) = self.streams.iter_mut().find(|s| s.sn == sn) {
                s.given_up = false;
                s.retries = 0;
                s.retry_at = None;
                if !self.paused {
                    Self::start(m, s);
                }
            }
        }
        if let Some(sn) = toggle {
            self.toggle_apart(m, &sn);
        }

        // A tile's right-click menu.
        if let Some((key, pos, opened)) = self.menu.clone() {
            let mut act: Option<&str> = None;
            let tile = self.tiles.iter().find(|t| t.key == key);
            let (dual, apart, zoomed, name) = tile.map(|t| (t.dual, t.part.is_some(), t.view.zoomed(), t.name.clone())).unwrap_or_default();
            let (_, close) = popup(ui, Id::unique("grid-tile-menu"), pos, Align2::LEFT_TOP, 230.0, opened, |ui| {
                if menu_item(ui, &format!("Open {name}"), false, Id::unique("gm-open")) {
                    act = Some("open");
                }
                if zoomed && menu_item(ui, "Reset zoom", false, Id::unique("gm-zoom")) {
                    act = Some("zoom");
                }
                if dual && menu_item(ui, if apart { "Show the lenses together" } else { "Show the lenses apart" }, false, Id::unique("gm-lens")) {
                    act = Some("lens");
                }
            });
            if close || act.is_some() || tile.is_none() {
                self.menu = None;
            }
            let sn = sn_of(&key).to_string();
            match act {
                Some("open") => nav = Some(Nav::Player { sn, tab: "live", event: None }),
                Some("zoom") => {
                    if let Some(t) = self.tiles.iter_mut().find(|t| t.key == key) {
                        t.view.reset_zoom();
                    }
                }
                Some("lens") => self.toggle_apart(m, &sn),
                _ => {}
            }
        }

        // The note at the bottom ("Layout saved", or a reset with Undo).
        if let Some((s, at, undo)) = self.note.clone() {
            if at.elapsed() > Duration::from_secs(6) {
                self.note = None;
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(500));
                let c = Pos2::new(full.center().x, full.bottom() - 40.0);
                let action = undo.as_ref().map(|_| "Undo");
                let tw = text_width(ui, &s, font(13.0));
                let aw = action.map(|a| text_width(ui, a, bold(13.0)) + 18.0).unwrap_or(0.0);
                let r = Rect::from_center_size(c, Vec2::new(tw + aw + 24.0, 32.0));
                let resp = click_enabled(ui, r, Id::unique("grid-note"), undo.is_some());
                ui.painter().rect_filled(r, 10, if undo.is_some() && resp.hovered() { LINE } else { PANEL2 });
                text(ui, Pos2::new(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, &s, font(13.0), TEXT);
                if let Some(a) = action {
                    text(ui, Pos2::new(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, a, bold(13.0), ACCENT);
                }
                if resp.clicked() {
                    if let Some(u) = undo {
                        m.settings.set_grid_layout(&u.stored);
                        m.settings.set_grid_big(&u.stored_big);
                        self.order = u.order;
                        self.big = u.big;
                        self.rebuild(m);
                    }
                    self.note = None;
                }
            }
        }

        // The picker: which cameras (at most MAX_TILES).
        if let Some(opened) = self.picker {
            let mut picked: Vec<String> = self.streams.iter().map(|s| s.sn.clone()).collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(sn: &str, model: &str) -> Device {
        Device { sn: sn.into(), name: sn.into(), model: model.into(), kind: eufy_core::DeviceKind::Camera, station_sn: None, channel: None, capabilities: Default::default(), props: Default::default() }
    }

    #[test]
    fn layouts_follow_the_cameras() {
        let cams = vec![cam("A", "T8160"), cam("S4", "T8172"), cam("B", "T8160")];
        let k = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(layout_for(&cams, &[]), k(&["A", "S4", "B"]));
        // Saved order kept; a camera no longer shown dropped; a new one added at the end.
        assert_eq!(layout_for(&cams, &k(&["B", "GONE", "A"])), k(&["B", "A", "S4"]));
        // Lenses apart: both kept where they were; one listed alone gets the other next to it.
        assert_eq!(layout_for(&cams, &k(&["S4:ptz", "A", "S4:wide", "B"])), k(&["S4:ptz", "A", "S4:wide", "B"]));
        assert_eq!(layout_for(&cams, &k(&["S4:ptz", "A"])), k(&["S4:ptz", "S4:wide", "A", "B"]));
        // Whole and apart both listed: the first wins. A lens of a single-lens camera means the camera.
        assert_eq!(layout_for(&cams, &k(&["S4", "S4:wide", "A:ptz"])), k(&["S4", "A", "B"]));
        assert_eq!(default_order(&cams), k(&["A", "S4", "B"]));
    }
}
