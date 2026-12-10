//! A camera's activity zone editor (Android's ZonesScreen.kt, the web's zones.js): the parts of the picture where
//! motion counts, drawn over the latest event picture (the S4's wide lens) or a preset's picture (the S4's PTZ lens,
//! one list per preset position). Zones are fractions 0–1 of the lens's picture, never pixels.
//!
//! Click a zone to select it, drag a corner to move it, drag inside the selected zone to move it whole (kept inside
//! the picture). Unsaved edits are kept per list (lens / position) until Save or Undo, so switching loses nothing.
//! Save writes only the list on screen, and only on the user's click; then the zones are read again and redrawn
//! from what the HomeBase holds.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, CursorIcon, Id, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, Vec2};
use eufy_core::{ActivityZones, Backend, PtzPreset, Zone, ZoneLens, ZoneList, ZonePoint};

use crate::app::Nav;
use crate::cache::Cache;
use crate::homebase::page_column;
use crate::icons::{self, Icon};
use crate::jpeg::Keep;
use crate::model::Model;
use crate::rt::{self, Tx};
use crate::theme::*;
use crate::widgets::*;

/// A lens's picture shape when there's no picture to take it from.
const ASPECT_16_9: f32 = 16.0 / 9.0;
/// How near (px) a press must be to a corner to drag it.
const HANDLE_HIT: f32 = 11.0;

enum Msg {
    Zones(Result<Option<ActivityZones>, String>),
    /// The S4's saved preset positions (the enabled ones), or None when they couldn't be read.
    Presets(Option<Vec<PtzPreset>>),
    /// A list's picture (None: the wide lens; Some: a PTZ position): `img` None when there's none to be had.
    Picture { position: Option<i32>, img: Option<egui::ColorImage> },
    /// A picture found in the app's cache for the position strip (no camera read).
    Thumb { position: i32, img: egui::ColorImage },
    /// A save's outcome: the list sent, and the zones read again after it (None when that read failed).
    Saved { list: ZoneList, err: Option<String>, zones: Option<ActivityZones> },
}

/// What a drag on the picture is doing.
enum Drag {
    /// Corner `k` of zone `z`.
    Corner(usize, usize),
    /// Zone `z` as a whole: its points when the drag began, and where it began (fractions).
    Move(usize, Vec<ZonePoint>, (f64, f64)),
}

pub struct ZonesUi {
    sn: String,
    backend: Arc<Backend>,
    cache: Cache,
    ctx: egui::Context,
    tx: Tx<Msg>,
    rx: std::sync::mpsc::Receiver<Msg>,
    zones: Option<ActivityZones>,
    loading: bool,
    error: Option<String>,
    presets: Vec<PtzPreset>,
    /// The preset list couldn't be read (offered again with a click).
    presets_failed: bool,
    lens: ZoneLens,
    /// The PTZ position shown (on the PTZ lens).
    position: Option<i32>,
    /// Pictures by list (None: the wide lens); a key with None: there's no picture for it.
    pictures: HashMap<Option<i32>, Option<TextureHandle>>,
    /// Lists whose picture was asked for (the cache's at once, then the camera's).
    asked: HashSet<Option<i32>>,
    /// Unsaved edits by [`ZoneList::key`].
    drafts: HashMap<String, Vec<Zone>>,
    selected: Option<usize>,
    drag: Option<Drag>,
    /// The list being saved.
    saving: Option<String>,
    /// The last save's outcome: Ok("Saved") or the error.
    status: Option<Result<String, String>>,
    /// Tests: `EUFYX_SELFTEST=zones` steps through selecting, adding a draft zone and the PTZ lens (never saves).
    selftest: Option<(u8, Instant)>,
}

fn key_of(lens: ZoneLens, position: Option<i32>) -> String { ZoneList { lens, position, zones: vec![] }.key() }

/// Zones as the camera's 0–1000 points (the core's rounding): a zone dragged away and back is unchanged.
fn device_form(zones: &[Zone]) -> Vec<Vec<(i64, i64)>> {
    let d = |f: f64| ((f * 1000.0).round() as i64).clamp(0, 1000);
    zones.iter().map(|z| z.points.iter().map(|p| (d(p.x), d(p.y))).collect()).collect()
}

impl ZonesUi {
    pub fn new(m: &Model, sn: &str) -> ZonesUi {
        let (tx, rx) = rt::channel(&m.ctx);
        let selftest = (std::env::var("EUFYX_SELFTEST").as_deref() == Ok("zones")).then(|| (0, Instant::now()));
        let mut z = ZonesUi {
            sn: sn.into(), backend: m.backend.clone(), cache: m.cache.clone(), ctx: m.ctx.clone(), tx, rx, zones: None, loading: false, error: None,
            presets: vec![], presets_failed: false, lens: ZoneLens::Wide, position: None, pictures: HashMap::new(), asked: HashSet::new(), drafts: HashMap::new(),
            selected: None, drag: None, saving: None, status: None, selftest,
        };
        // Fresh from the HomeBase: another app may have changed the zones since the table was last read.
        z.load(true);
        z.want_picture(None);
        z
    }

    /// Read the zones (`fresh`: the HomeBase's table again), then the S4's preset list.
    fn load(&mut self, fresh: bool) {
        self.loading = true;
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            let z = b.activity_zones(&sn, fresh).await.map_err(|e| e.to_string());
            let per_position = matches!(&z, Ok(Some(z)) if z.per_position);
            tx.send(Msg::Zones(z));
            if per_position {
                tx.send(Msg::Presets(b.ptz_preset_list(&sn).await.ok().map(|list| list.into_iter().filter(|p| p.enabled).collect())));
            }
        });
    }

    /// A list's picture, once (until a refresh): the app's cache at once, then the camera's (the latest event picture
    /// for the wide lens, the preset's picture for a PTZ position; both reads), as the web and Android read it each
    /// visit: a preset saved again at a new angle shows its new view. Cropped to the lens.
    fn want_picture(&mut self, position: Option<i32>) {
        if !self.asked.insert(position) { return; }
        let (b, sn, tx, cache, ctx) = (self.backend.clone(), self.sn.clone(), self.tx.clone(), self.cache.clone(), self.ctx.clone());
        rt::spawn(async move {
            let keep = if position.is_some() { Keep::Ptz } else { Keep::Wide };
            let (c, sn2) = (cache.clone(), sn.clone());
            let decode = |j: Vec<u8>| rt::blocking(move || crate::jpeg::decode(&j, 1280, keep));
            let cached = rt::blocking(move || match position {
                None => c.picture(&sn2).map(|p| p.0),
                Some(i) => c.preset_picture(&sn2, i),
            }).await.flatten();
            let had = cached.is_some();
            if let Some(j) = cached {
                if let Some(img) = decode(j).await.flatten() {
                    tx.send(Msg::Picture { position, img: Some(img) });
                    ctx.request_repaint();
                }
            }
            let fresh = match position {
                None => b.latest_picture(&sn).await.ok().flatten().inspect(|p| cache.save_picture(&sn, &p.jpeg, p.taken_at.as_deref())).map(|p| p.jpeg),
                Some(i) => b.preset_picture(&sn, i).await.ok().flatten().inspect(|p| cache.save_preset_picture(&sn, i, &p.jpeg)).map(|p| p.jpeg),
            };
            let img = match fresh { Some(j) => decode(j).await.flatten(), None => None };
            // No camera picture: keep the cached one on screen.
            if img.is_some() || !had {
                tx.send(Msg::Picture { position, img });
                ctx.request_repaint();
            }
        });
    }

    /// The position strip's pictures the app already has (no camera reads).
    fn cached_thumbs(&self, ids: Vec<i32>) {
        let (sn, tx, cache) = (self.sn.clone(), self.tx.clone(), self.cache.clone());
        rt::spawn(async move {
            rt::blocking(move || {
                for i in ids {
                    if let Some(img) = cache.preset_picture(&sn, i).and_then(|j| crate::jpeg::decode(&j, 320, Keep::Ptz)) {
                        tx.send(Msg::Thumb { position: i, img });
                    }
                }
            })
            .await;
        });
    }

    fn poll(&mut self, m: &Model) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Zones(r) => {
                    self.loading = false;
                    match r {
                        Ok(z) => {
                            self.error = z.is_none().then(|| "This camera's activity zones can't be changed here.".to_string());
                            self.zones = z;
                        }
                        Err(e) => self.error = Some(e),
                    }
                    self.clamp_selection();
                }
                Msg::Presets(None) => self.presets_failed = true,
                Msg::Presets(Some(list)) => {
                    self.presets_failed = false;
                    self.cached_thumbs(list.iter().map(|p| p.id).filter(|id| !self.asked.contains(&Some(*id))).collect());
                    self.presets = list;
                    if self.lens == ZoneLens::Ptz && self.position.is_none() {
                        self.show_list(ZoneLens::Ptz, self.positions().first().copied());
                    }
                }
                Msg::Picture { position, img } => {
                    let tex = img.map(|img| m.ctx.load_texture(format!("zones-{}-{position:?}", self.sn), img, egui::TextureOptions::LINEAR));
                    self.pictures.insert(position, tex);
                }
                Msg::Thumb { position, img } => {
                    if !self.pictures.contains_key(&Some(position)) {
                        let tex = m.ctx.load_texture(format!("zones-{}-{position}", self.sn), img, egui::TextureOptions::LINEAR);
                        self.pictures.insert(Some(position), Some(tex));
                    }
                }
                Msg::Saved { list, err, zones } => {
                    self.saving = None;
                    match err {
                        None => {
                            let key = list.key();
                            self.drafts.remove(&key);
                            match zones {
                                Some(z) => self.zones = Some(z),
                                // The read after it failed: show the zones as sent.
                                None => if let Some(z) = self.zones.as_mut() {
                                    z.lists.retain(|l| l.key() != key);
                                    z.lists.push(list);
                                },
                            }
                            self.status = Some(Ok("Saved".into()));
                            self.clamp_selection();
                        }
                        Some(e) => self.status = Some(Err(format!("Not saved: {e}"))),
                    }
                }
            }
        }
    }

    // ---- lists --------------------------------------------------------------------------------------------------

    fn key(&self) -> String { key_of(self.lens, self.position) }

    /// The PTZ positions to offer: the saved presets, and any position that holds zones without one.
    fn positions(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self.presets.iter().map(|p| p.id).collect();
        if let Some(z) = &self.zones {
            v.extend(z.lists.iter().filter(|l| l.lens == ZoneLens::Ptz && !l.zones.is_empty()).filter_map(|l| l.position));
        }
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Whether the list on screen can be edited (a PTZ lens needs a position).
    fn editable(&self) -> bool { self.zones.is_some() && (self.lens == ZoneLens::Wide || self.position.is_some()) && self.saving.is_none() }

    fn stored_of(&self, lens: ZoneLens, position: Option<i32>) -> Vec<Zone> { self.zones.as_ref().map(|z| z.list(lens, position).zones).unwrap_or_default() }

    /// The zones on screen: the unsaved edit, else what the camera holds.
    fn shown(&self) -> Vec<Zone> { self.drafts.get(&self.key()).cloned().unwrap_or_else(|| self.stored_of(self.lens, self.position)) }

    /// Whether a list has edits not saved yet.
    fn dirty(&self, lens: ZoneLens, position: Option<i32>) -> bool {
        self.drafts.get(&key_of(lens, position)).is_some_and(|d| device_form(d) != device_form(&self.stored_of(lens, position)))
    }

    /// The list on screen, for changing (an unsaved edit from now on).
    fn edit(&mut self) -> &mut Vec<Zone> {
        let stored = self.stored_of(self.lens, self.position);
        self.drafts.entry(self.key()).or_insert(stored)
    }

    fn show_list(&mut self, lens: ZoneLens, position: Option<i32>) {
        self.lens = lens;
        self.position = position;
        self.selected = None;
        self.drag = None;
        self.status = None;
        if lens == ZoneLens::Wide { self.want_picture(None) } else if let Some(p) = position { self.want_picture(Some(p)) }
    }

    fn clamp_selection(&mut self) {
        if self.selected.is_some_and(|s| s >= self.shown().len()) { self.selected = None; }
    }

    /// The picture of the list on screen: Some(None) when there's none, None while it's read.
    fn picture(&self) -> Option<Option<&TextureHandle>> {
        let at = if self.lens == ZoneLens::Wide { None } else { self.position };
        self.pictures.get(&at).map(Option::as_ref)
    }

    /// Width / height of the picture zones are drawn over.
    fn aspect(&self) -> f32 {
        match self.picture() {
            Some(Some(t)) => { let [w, h] = t.resolution(); w as f32 / h.max(1) as f32 }
            _ => ASPECT_16_9,
        }
    }

    /// A new zone in the middle: as many corners as the list's zones have (the core keeps them alike), else the
    /// camera's own; a hexagon that looks regular on this picture (a square for four corners).
    fn add_zone(&mut self) {
        let Some(z) = &self.zones else { return };
        let n = self.shown().first().map(|z| z.points.len()).unwrap_or(z.sides).max(3);
        let ry = 0.15 * self.aspect() as f64;
        let turn = if n == 4 { std::f64::consts::FRAC_PI_4 } else { 0.0 };
        let points = (0..n)
            .map(|k| {
                let a = turn + std::f64::consts::TAU * k as f64 / n as f64;
                ZonePoint { x: (0.5 + 0.15 * a.cos()).clamp(0.0, 1.0), y: (0.5 + ry * a.sin()).clamp(0.0, 1.0) }
            })
            .collect();
        let list = self.edit();
        list.push(Zone { points });
        self.selected = Some(list.len() - 1);
        self.status = None;
    }

    /// Only ever from the user's click on Save.
    fn save(&mut self) {
        let key = self.key();
        let list = ZoneList { lens: self.lens, position: self.position, zones: self.shown() };
        self.saving = Some(key);
        self.status = None;
        self.drag = None;
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            let err = b.set_activity_zones(&sn, list.clone()).await.err().map(|e| e.to_string());
            // Redrawn from what the core holds now (a confirmed write updates its table).
            let zones = if err.is_none() { b.activity_zones(&sn, false).await.ok().flatten() } else { None };
            tx.send(Msg::Saved { list, err, zones });
        });
    }

    // ---- the page -----------------------------------------------------------------------------------------------

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model, f5: bool) -> Option<Nav> {
        self.poll(m);
        self.run_selftest(m);
        if self.loading || self.saving.is_some() || self.selftest.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        let name = m.device(&self.sn).map(|d| d.name.clone()).unwrap_or_else(|| "Camera".into());
        let (back, refresh) = page_header(ui, "Activity zones", true, true);
        if (refresh || f5) && self.saving.is_none() {
            self.load(true);
            // The pictures again too (a preset may have been saved at a new angle).
            self.asked.clear();
            if self.lens == ZoneLens::Wide { self.want_picture(None) } else if let Some(p) = self.position { self.want_picture(Some(p)) }
        }
        page_column(ui, "zones-scroll", |ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
            text_clipped(ui, Pos2::new(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, &name, bold(16.0), TEXT, r.width() - 8.0);
            ui.add_space(10.0);
            if self.zones.is_none() {
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                if self.loading {
                    spinner(ui, Pos2::new(r.left() + 14.0, r.center().y), 7.0, ACCENT, 2.0);
                    text(ui, Pos2::new(r.left() + 30.0, r.center().y), Align2::LEFT_CENTER, "Reading the zones from the HomeBase…", font(13.0), MUTED);
                } else if let Some(e) = &self.error {
                    text_clipped(ui, Pos2::new(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, &format!("Couldn't read the zones: {e}"), font(13.0), BAD, r.width() - 8.0);
                }
                return;
            }
            if self.zones.as_ref().is_some_and(|z| z.per_position) {
                self.lens_tabs(ui);
                if self.lens == ZoneLens::Ptz {
                    ui.add_space(12.0);
                    self.position_strip(ui);
                }
                ui.add_space(12.0);
            }
            self.canvas(ui);
            ui.add_space(10.0);
            let copy = if self.shown().is_empty() { "No zones: the whole picture is watched." } else { "Only motion inside the zones starts a recording." };
            para(ui, copy, 13.0, MUTED);
            ui.add_space(12.0);
            self.buttons(ui);
            if let (Some(e), false) = (&self.error, self.loading) {
                ui.add_space(12.0);
                para(ui, &format!("Couldn't read the zones again: {e}"), 12.5, BAD);
            }
            if self.zones.as_ref().is_some_and(|z| !z.from_station) {
                ui.add_space(12.0);
                para(ui, "Read from eufy's cloud copy: the HomeBase's own table hasn't arrived.", 12.0, MUTED);
            }
        });
        back.then_some(Nav::Back)
    }

    /// "Wide lens" | "PTZ lens", each with a dot while it has unsaved edits.
    fn lens_tabs(&mut self, ui: &mut Ui) {
        let ptz_dirty = self.positions().into_iter().any(|p| self.dirty(ZoneLens::Ptz, Some(p)));
        let tabs = [(ZoneLens::Wide, "Wide lens", self.dirty(ZoneLens::Wide, None)), (ZoneLens::Ptz, "PTZ lens", ptz_dirty)];
        let f = bold(13.0);
        let widths: Vec<f32> = tabs.iter().map(|(_, l, dot)| text_width(ui, l, f.clone()) + 28.0 + if *dot { 12.0 } else { 0.0 }).collect();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(widths.iter().sum::<f32>() + 4.0, 34.0), Sense::hover());
        ui.painter().rect_filled(rect, 10, PANEL);
        ui.painter().rect_stroke(rect, 10, Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        let mut x = rect.left() + 2.0;
        for (k, (lens, label, dot)) in tabs.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(x, rect.top() + 2.0), Vec2::new(widths[k], 30.0));
            let on = *lens == self.lens;
            let resp = click_enabled(ui, r, Id::unique(("zones-lens", &self.sn, k)), self.saving.is_none());
            ui.painter().rect_filled(r, 8, if on { ACCENT } else if resp.hovered() { PANEL2 } else { Color32::TRANSPARENT });
            let tr = text(ui, Pos2::new(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, label, f.clone(), if on { Color32::WHITE } else { TEXT });
            if *dot {
                ui.painter().circle_filled(Pos2::new(tr.right() + 8.0, r.center().y), 3.5, if on { Color32::WHITE } else { WARN });
            }
            if resp.clicked() && !on {
                let position = if *lens == ZoneLens::Ptz { self.position.or(self.positions().first().copied()) } else { None };
                self.show_list(*lens, position);
            }
            x += widths[k];
        }
    }

    /// The PTZ lens's positions: a tile each with its picture (when the app has it), "Preset N", a dot while it has
    /// unsaved edits.
    fn position_strip(&mut self, ui: &mut Ui) {
        let positions = self.positions();
        if positions.is_empty() && self.presets_failed {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
            text(ui, Pos2::new(r.left() + 2.0, r.center().y), Align2::LEFT_CENTER, "Couldn't read the presets. Click to try again.", font(13.0), BAD);
            if resp.hovered() { ui.ctx().set_cursor_icon(CursorIcon::PointingHand); }
            if resp.clicked() { self.load(true); }
            return;
        }
        if positions.is_empty() {
            para(ui, "No preset positions yet. Save one from the player's PTZ pad first.", 13.0, MUTED);
            return;
        }
        let (tw, th) = (120.0, 120.0 * 9.0 / 16.0);
        let row_w = ui.available_width();
        let per_row = ((row_w + 10.0) / (tw + 10.0)).floor().max(1.0) as usize;
        let rows = positions.len().div_ceil(per_row);
        let (area, _) = ui.allocate_exact_size(Vec2::new(row_w, rows as f32 * (th + 30.0)), Sense::hover());
        for (i, pos) in positions.iter().enumerate() {
            let at = Pos2::new(area.left() + (i % per_row) as f32 * (tw + 10.0), area.top() + (i / per_row) as f32 * (th + 30.0));
            let pic = Rect::from_min_size(at, Vec2::new(tw, th));
            let on = self.position == Some(*pos);
            let resp = click_enabled(ui, Rect::from_min_size(at, Vec2::new(tw, th + 24.0)), Id::unique(("zones-pos", &self.sn, *pos)), self.saving.is_none());
            ui.painter().rect_filled(pic, 10, Color32::from_rgb(0x0A, 0x0B, 0x0E));
            match self.pictures.get(&Some(*pos)) {
                Some(Some(tex)) => crate::home::paint_cover(ui, tex, pic, Color32::WHITE, egui::CornerRadius::same(10)),
                _ => icons::paint_at(ui.painter(), Icon::Camera, pic.center(), 20.0, MUTED),
            }
            let stroke = if on { Stroke::new(2.0, ACCENT) } else if resp.hovered() { Stroke::new(1.0, MUTED) } else { Stroke::new(1.0, LINE) };
            ui.painter().rect_stroke(pic, 10, stroke, egui::StrokeKind::Inside);
            let label = if self.presets.iter().any(|p| p.id == *pos) { format!("Preset {}", pos + 1) } else { format!("Position {}", pos + 1) };
            let tr = text(ui, Pos2::new(pic.left() + 2.0, pic.bottom() + 12.0), Align2::LEFT_CENTER, &label, if on { bold(12.5) } else { font(12.5) }, if on { TEXT } else { MUTED });
            if self.dirty(ZoneLens::Ptz, Some(*pos)) {
                ui.painter().circle_filled(Pos2::new(tr.right() + 7.0, tr.center().y), 3.5, WARN);
            }
            if resp.clicked() && !on {
                self.show_list(ZoneLens::Ptz, Some(*pos));
            }
        }
        ui.add_space(4.0);
        para(ui, "Each preset position has its own zones.", 12.5, MUTED);
    }

    /// The picture (or a dark box) with the zones over it; clicks and drags edit them.
    fn canvas(&mut self, ui: &mut Ui) {
        let aspect = self.aspect();
        let w = ui.available_width();
        let h = (w / aspect).min(480.0);
        let (outer, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
        let pic = Rect::from_center_size(outer.center(), Vec2::new(h * aspect, h));
        let radius = egui::CornerRadius::same(12);
        ui.painter().rect_filled(pic, radius, Color32::from_rgb(0x0A, 0x0B, 0x0E));
        match self.picture() {
            Some(Some(tex)) => crate::home::paint_cover(ui, tex, pic, Color32::WHITE, radius),
            Some(None) => { text(ui, pic.center(), Align2::CENTER_CENTER, "No picture yet", font(14.0), MUTED); }
            None if self.lens == ZoneLens::Ptz && self.position.is_none() => { text(ui, pic.center(), Align2::CENTER_CENTER, "No picture yet", font(14.0), MUTED); }
            None => spinner(ui, pic.center(), 9.0, ACCENT, 2.5),
        }
        let resp = ui.interact(pic, Id::unique(("zones-canvas", &self.sn)), Sense::click_and_drag());
        if self.editable() {
            self.interact(ui, &resp, pic);
        }
        let zones = self.shown();
        for (i, z) in zones.iter().enumerate() {
            if Some(i) != self.selected { paint_zone(ui, pic, z, false); }
        }
        if let Some(z) = self.selected.and_then(|s| zones.get(s)) {
            paint_zone(ui, pic, z, true);
        }
    }

    fn interact(&mut self, ui: &Ui, resp: &egui::Response, pic: Rect) {
        let zones = self.shown();
        if resp.drag_started() {
            if let Some(p0) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()) {
                self.drag = self.selected.and_then(|s| corner_at(pic, zones.get(s)?, p0).map(|k| Drag::Corner(s, k))).or_else(|| {
                    let z = zone_at(pic, &zones, p0, self.selected)?;
                    self.selected = Some(z);
                    Some(Drag::Move(z, zones[z].points.clone(), frac(pic, p0)))
                });
            }
        }
        if resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let (fx, fy) = frac(pic, p);
                match &self.drag {
                    Some(Drag::Corner(z, k)) => {
                        let (z, k) = (*z, *k);
                        if let Some(pt) = self.edit().get_mut(z).and_then(|z| z.points.get_mut(k)) {
                            *pt = ZonePoint { x: fx.clamp(0.0, 1.0), y: fy.clamp(0.0, 1.0) };
                        }
                    }
                    Some(Drag::Move(z, from, (sx, sy))) => {
                        let (z, moved) = (*z, moved_inside(from, fx - sx, fy - sy));
                        if let Some(zone) = self.edit().get_mut(z) { zone.points = moved; }
                    }
                    None => {}
                }
                self.status = None;
            }
            if self.drag.is_some() { ui.ctx().set_cursor_icon(CursorIcon::Grabbing); }
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
        if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                self.selected = zone_at(pic, &zones, p, self.selected);
            }
        }
        if self.drag.is_none() {
            if let Some(p) = resp.hover_pos() {
                if self.selected.and_then(|s| corner_at(pic, zones.get(s)?, p)).is_some() {
                    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                } else if zone_at(pic, &zones, p, self.selected).is_some() {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                }
            }
        }
    }

    /// Add zone · Delete zone · Undo changes · Save, then the limit hint and how the last save went.
    fn buttons(&mut self, ui: &mut Ui) {
        let Some(max) = self.zones.as_ref().map(|z| z.max_zones) else { return };
        let n = self.shown().len();
        let editable = self.editable();
        let dirty = self.dirty(self.lens, self.position);
        let mut add = false;
        let mut delete = false;
        let mut undo = false;
        let mut save = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            add = pill(ui, Some(Icon::Plus), "Add zone", editable && n < max, false, Id::unique(("zones-add", &self.sn)));
            delete = pill(ui, Some(Icon::Trash), "Delete zone", editable && self.selected.is_some(), false, Id::unique(("zones-del", &self.sn)));
            undo = pill(ui, Some(Icon::Replay), "Undo changes", editable && dirty, false, Id::unique(("zones-undo", &self.sn)));
            save = pill(ui, Some(Icon::Check), "Save", editable && dirty, true, Id::unique(("zones-save", &self.sn)));
        });
        if add { self.add_zone(); }
        if delete {
            if let Some(s) = self.selected.take() {
                let list = self.edit();
                if s < list.len() { list.remove(s); }
                self.status = None;
            }
        }
        if undo {
            self.drafts.remove(&self.key());
            self.selected = None;
            self.status = None;
        }
        if save { self.save(); }
        ui.add_space(10.0);
        if n >= max && editable {
            para(ui, &format!("At most {max} zones"), 12.5, MUTED);
        }
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
        if self.saving.is_some() {
            spinner(ui, Pos2::new(r.left() + 10.0, r.center().y), 6.0, ACCENT, 2.0);
            text(ui, Pos2::new(r.left() + 24.0, r.center().y), Align2::LEFT_CENTER, "Saving…", font(13.0), MUTED);
        } else if let Some(s) = &self.status {
            match s {
                Ok(t) => { text(ui, Pos2::new(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, t, bold(13.0), OK); }
                Err(e) => { text_clipped(ui, Pos2::new(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, e, font(13.0), BAD, r.width() - 8.0); }
            }
        }
    }

    /// `EUFYX_SELFTEST=zones`: once the zones and the picture are in, select the first zone; 5 s later add a draft
    /// zone (kept in memory); 5 s later the PTZ lens; 5 s later select its first zone. Logged; nothing is saved.
    fn run_selftest(&mut self, m: &Model) {
        let Some((step, at)) = self.selftest else { return };
        let wait = at.elapsed() >= Duration::from_secs(5);
        match step {
            0 if self.zones.is_some() && (self.picture().is_some() || at.elapsed() >= Duration::from_secs(15)) => {
                self.selected = (!self.shown().is_empty()).then_some(0);
                m.log(&format!("[selftest] zones: {} on the wide lens, picture {}", self.shown().len(), matches!(self.picture(), Some(Some(_)))));
                self.selftest = Some((1, Instant::now()));
            }
            1 if wait => {
                self.add_zone();
                m.log(&format!("[selftest] zones: draft zone added ({} on screen, unsaved {})", self.shown().len(), self.dirty(self.lens, self.position)));
                self.selftest = Some((2, Instant::now()));
            }
            2 if wait => {
                if self.zones.as_ref().is_some_and(|z| z.per_position) {
                    self.show_list(ZoneLens::Ptz, self.positions().first().copied());
                }
                m.log(&format!("[selftest] zones: PTZ lens, positions {:?}, showing {:?}", self.positions(), self.position));
                self.selftest = Some((3, Instant::now()));
            }
            3 if wait => {
                self.selected = (!self.shown().is_empty()).then_some(0);
                m.log(&format!("[selftest] zones: {} at this position, picture {}; done", self.shown().len(), matches!(self.picture(), Some(Some(_)))));
                self.selftest = None;
            }
            _ => {}
        }
    }
}

/// A fraction of the picture → a point on screen.
fn on_screen(pic: Rect, p: &ZonePoint) -> Pos2 { Pos2::new(pic.left() + p.x as f32 * pic.width(), pic.top() + p.y as f32 * pic.height()) }

/// A point on screen → fractions of the picture (not clamped).
fn frac(pic: Rect, p: Pos2) -> (f64, f64) { (((p.x - pic.left()) / pic.width()) as f64, ((p.y - pic.top()) / pic.height()) as f64) }

/// The corner of `z` within reach of `p`, if any.
fn corner_at(pic: Rect, z: &Zone, p: Pos2) -> Option<usize> {
    z.points.iter().map(|q| on_screen(pic, q).distance(p)).enumerate().filter(|(_, d)| *d <= HANDLE_HIT).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| k)
}

/// The zone under `p`: the selected one first (it's drawn on top), else the last drawn.
fn zone_at(pic: Rect, zones: &[Zone], p: Pos2, selected: Option<usize>) -> Option<usize> {
    let inside = |i: usize| contains(&zones[i].points.iter().map(|q| on_screen(pic, q)).collect::<Vec<_>>(), p);
    selected.filter(|s| *s < zones.len() && inside(*s)).or_else(|| (0..zones.len()).rev().find(|i| inside(*i)))
}

/// Even-odd point-in-polygon.
fn contains(poly: &[Pos2], p: Pos2) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// `from` moved by (dx, dy), the move cut short so every corner stays inside the picture.
fn moved_inside(from: &[ZonePoint], dx: f64, dy: f64) -> Vec<ZonePoint> {
    let (min_x, max_x) = from.iter().fold((1.0f64, 0.0f64), |(lo, hi), p| (lo.min(p.x), hi.max(p.x)));
    let (min_y, max_y) = from.iter().fold((1.0f64, 0.0f64), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
    let dx = dx.clamp(-min_x, (1.0 - max_x).max(-min_x));
    let dy = dy.clamp(-min_y, (1.0 - max_y).max(-min_y));
    from.iter().map(|p| ZonePoint { x: (p.x + dx).clamp(0.0, 1.0), y: (p.y + dy).clamp(0.0, 1.0) }).collect()
}

/// A zone: filled in the accent colour at about a quarter, a 2 px edge; the selected one brighter, with round
/// handles on its corners.
fn paint_zone(ui: &Ui, pic: Rect, z: &Zone, selected: bool) {
    let pts: Vec<Pos2> = z.points.iter().map(|p| on_screen(pic, p)).collect();
    let mut mesh = egui::epaint::Mesh::default();
    let fill = alpha(ACCENT, if selected { 0.38 } else { 0.25 });
    for p in &pts { mesh.colored_vertex(*p, fill); }
    for t in triangulate(&pts).chunks(3) { mesh.add_triangle(t[0], t[1], t[2]); }
    ui.painter().add(egui::Shape::mesh(mesh));
    let edge = if selected { Color32::from_rgb(0x9C, 0xC0, 0xFF) } else { ACCENT };
    ui.painter().add(egui::epaint::PathShape::closed_line(pts.clone(), Stroke::new(2.0, edge)));
    if selected {
        for p in pts {
            ui.painter().circle(p, 6.0, Color32::WHITE, Stroke::new(2.0, ACCENT));
        }
    }
}

/// Triangles (vertex indices) that fill a polygon, concave ones too (ear clipping); one that crosses itself is
/// finished with a fan.
fn triangulate(pts: &[Pos2]) -> Vec<u32> {
    let n = pts.len();
    if n < 3 { return vec![]; }
    let cross = |o: Pos2, a: Pos2, b: Pos2| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let area: f32 = (0..n).map(|i| { let (a, b) = (pts[i], pts[(i + 1) % n]); a.x * b.y - b.x * a.y }).sum();
    let turn = if area >= 0.0 { 1.0 } else { -1.0 };
    let mut left: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity((n - 2) * 3);
    while left.len() > 3 {
        let m = left.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (left[(i + m - 1) % m], left[i], left[(i + 1) % m]);
            if cross(pts[a], pts[b], pts[c]) * turn <= 0.0 { return false; }
            !left.iter().any(|&q| q != a && q != b && q != c && {
                let p = pts[q];
                cross(pts[a], pts[b], p) * turn >= 0.0 && cross(pts[b], pts[c], p) * turn >= 0.0 && cross(pts[c], pts[a], p) * turn >= 0.0
            })
        });
        let Some(i) = ear else { break };
        out.extend([left[(i + m - 1) % m], left[i], left[(i + 1) % m]]);
        left.remove(i);
    }
    for k in 1..left.len() - 1 {
        out.extend([left[0], left[k], left[k + 1]]);
    }
    out.into_iter().map(|i| i as u32).collect()
}

/// A rounded button sized to its label, with an icon; `primary` is filled with the accent.
fn pill(ui: &mut Ui, icon: Option<Icon>, label: &str, enabled: bool, primary: bool, id: Id) -> bool {
    let f = bold(13.5);
    let w = text_width(ui, label, f.clone()) + 28.0 + if icon.is_some() { 22.0 } else { 0.0 };
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::hover());
    let resp = click_enabled(ui, r, id, enabled);
    let (fill, fg) = match (primary, enabled) {
        (true, true) => (if resp.hovered() { Color32::from_rgb(0x65, 0x9B, 0xFF) } else { ACCENT }, Color32::WHITE),
        (true, false) => (alpha(ACCENT, 0.3), white(0x99)),
        (false, true) => (if resp.hovered() { PANEL2 } else { PANEL }, TEXT),
        (false, false) => (PANEL, alpha(MUTED, 0.6)),
    };
    ui.painter().rect_filled(r, 18, fill);
    if !primary { ui.painter().rect_stroke(r, 18, Stroke::new(1.0, LINE), egui::StrokeKind::Inside); }
    let mut x = r.left() + 14.0;
    if let Some(i) = icon {
        icons::paint_at(ui.painter(), i, Pos2::new(x + 8.0, r.center().y), 16.0, fg);
        x += 22.0;
    }
    text(ui, Pos2::new(x, r.center().y), Align2::LEFT_CENTER, label, f, fg);
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(pts: &[Pos2], tris: &[u32]) -> f32 {
        tris.chunks(3).map(|t| {
            let (a, b, c) = (pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]);
            ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() / 2.0
        }).sum()
    }

    #[test]
    fn concave_zones_fill_exactly() {
        // An L shape (area 3), both ways round.
        let l = [Pos2::new(0.0, 0.0), Pos2::new(2.0, 0.0), Pos2::new(2.0, 1.0), Pos2::new(1.0, 1.0), Pos2::new(1.0, 2.0), Pos2::new(0.0, 2.0)];
        let t = triangulate(&l);
        assert_eq!(t.len(), 12);
        assert!((area(&l, &t) - 3.0).abs() < 1e-4);
        let mut r = l;
        r.reverse();
        assert!((area(&r, &triangulate(&r)) - 3.0).abs() < 1e-4);
        assert!(triangulate(&l[..2]).is_empty());
    }

    #[test]
    fn hit_tests() {
        let sq = [Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(10.0, 10.0), Pos2::new(0.0, 10.0)];
        assert!(contains(&sq, Pos2::new(5.0, 5.0)));
        assert!(!contains(&sq, Pos2::new(15.0, 5.0)));
        let pic = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 50.0));
        let z = Zone { points: vec![ZonePoint { x: 0.1, y: 0.1 }, ZonePoint { x: 0.5, y: 0.1 }, ZonePoint { x: 0.5, y: 0.5 }, ZonePoint { x: 0.1, y: 0.5 }] };
        assert_eq!(corner_at(pic, &z, Pos2::new(51.0, 6.0)), Some(1));
        assert_eq!(corner_at(pic, &z, Pos2::new(30.0, 15.0)), None);
        assert_eq!(zone_at(pic, std::slice::from_ref(&z), Pos2::new(30.0, 15.0), None), Some(0));
    }

    #[test]
    fn a_moved_zone_stays_inside() {
        let from = [ZonePoint { x: 0.2, y: 0.3 }, ZonePoint { x: 0.6, y: 0.3 }, ZonePoint { x: 0.6, y: 0.9 }];
        let to = moved_inside(&from, 0.7, -0.5);
        assert_eq!(to[1], ZonePoint { x: 1.0, y: 0.0 });
        assert!((to[0].x - 0.6).abs() < 1e-9 && (to[2].y - 0.6).abs() < 1e-9);
    }
}
