//! The PTZ pad's "more" panel (the web player's `PtzPanel.renderMore`): turn speed, auto-tracking and bullet→PTZ
//! linkage, calibration, cruise (auto-cruise, play the route once, a 360° look), the return to a default angle, and the
//! saved views with their pictures (go there, make one home, delete one). Tracking, linkage, calibration, cruise and
//! the default angle are the S4's alone; other pan/tilt cameras get turn speed and the saved views. Everything here
//! only ever runs on the user's click; deleting a preset and calibrating ask first.
//!
//! Values shown: what the camera reports in its params, else what was last set from here, else eufy's default (the
//! S4 reports none of these, so mostly the last value set here).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2};
use eufy_core::{Backend, Calibration, PtzOp, PtzPreset, PtzSettings};

use crate::icons::{self, Icon};
use crate::model::Model;
use crate::player::Controller;
use crate::rt::{self, Tx};
use crate::theme::*;
use crate::widgets::*;

const IDLE: [(&str, &str); 6] = [("10", "10 s"), ("20", "20 s"), ("40", "40 s"), ("60", "1 min"), ("120", "2 min"), ("300", "5 min")];
const SPEEDS: [(&str, &str); 3] = [("1", "Slow"), ("3", "Mid"), ("5", "Fast")];

enum MMsg {
    Presets(Result<Vec<PtzPreset>, String>),
    Picture(i32, Option<egui::ColorImage>),
    /// A slot's picture as saved on disk last time (shown until the camera's fresh one comes).
    Cached(i32, egui::ColorImage),
    /// A slot was just saved: read its picture again.
    Refetch(i32),
    /// "Make this home" went: the camera is parked on its home now.
    HomeSet(i32),
    Reported(PtzSettings),
    /// A setting write finished: (pref key, value) to remember on success, and what to say.
    Wrote { key: Option<(&'static str, i64)>, ok: Result<String, String> },
    Note(String),
    Calibrated(Result<Calibration, String>),
    Refresh,
}

#[derive(Clone, Copy, PartialEq)]
enum Confirm {
    Delete(i32),
    Calibrate,
}

pub struct PtzMore {
    sn: String,
    backend: Arc<Backend>,
    tx: Tx<MMsg>,
    rx: std::sync::mpsc::Receiver<MMsg>,
    pub open: bool,
    presets: Option<Vec<PtzPreset>>,
    presets_error: Option<String>,
    pictures: HashMap<i32, Option<TextureHandle>>,
    picture_queue: VecDeque<i32>,
    picture_busy: bool,
    /// Slots whose picture was read from the camera during this visit (a picture from disk is read again once).
    fresh: HashSet<i32>,
    /// The pad has asked for the slots and their pictures (once per visit).
    pad_loaded: bool,
    /// When the pad asked (the log times the pictures from there).
    pad_at: Option<Instant>,
    cache: crate::cache::Cache,
    reported: PtzSettings,
    /// Values written but not confirmed yet (shown meanwhile).
    pending: HashMap<&'static str, i64>,
    confirm: Option<Confirm>,
    calibrating: bool,
    note: Option<(String, Instant)>,
}

impl PtzMore {
    pub fn new(m: &Model, sn: &str) -> PtzMore {
        let (tx, rx) = rt::channel(&m.ctx);
        PtzMore {
            sn: sn.to_string(),
            backend: m.backend.clone(),
            tx,
            rx,
            open: false,
            presets: None,
            presets_error: None,
            pictures: HashMap::new(),
            picture_queue: VecDeque::new(),
            picture_busy: false,
            fresh: HashSet::new(),
            pad_loaded: false,
            pad_at: None,
            cache: m.cache.clone(),
            reported: PtzSettings::default(),
            pending: HashMap::new(),
            confirm: None,
            calibrating: false,
            note: None,
        }
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.confirm = None;
        if self.open {
            self.load();
        }
    }

    fn load(&mut self) {
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            if let Ok(s) = b.ptz_settings(&sn).await {
                tx.send(MMsg::Reported(s));
            }
            tx.send(MMsg::Presets(b.ptz_preset_list(&sn).await.map_err(|e| e.to_string())));
        });
    }

    /// The pad opened: once per visit, the slots' pictures saved last time at once, then the camera's list and fresh
    /// pictures (one at a time, as for the panel).
    pub fn load_pad(&mut self) {
        if self.pad_loaded {
            return;
        }
        self.pad_loaded = true;
        self.pad_at = Some(Instant::now());
        let (b, sn, tx, cache) = (self.backend.clone(), self.sn.clone(), self.tx.clone(), self.cache.clone());
        rt::spawn(async move {
            let (sn2, tx2) = (sn.clone(), tx.clone());
            rt::blocking(move || {
                for i in 0..4 {
                    if let Some(img) = cache.preset_picture(&sn2, i).and_then(|j| crate::jpeg::decode(&j, 320, crate::jpeg::Keep::Whole)) {
                        tx2.send(MMsg::Cached(i, img));
                    }
                }
            })
            .await;
            tx.send(MMsg::Presets(b.ptz_preset_list(&sn).await.map_err(|e| e.to_string())));
        });
    }

    /// Preset `slot` was just saved from the pad: it holds a position now, and its picture is read again once the
    /// camera has stored it with the slot (~2 s).
    pub fn saved(&mut self, slot: i32) {
        if let Some(p) = self.presets.as_mut().and_then(|l| l.iter_mut().find(|p| p.id == slot)) {
            p.enabled = true;
        }
        let tx = self.tx.clone();
        rt::spawn(async move {
            rt::sleep_ms(2000).await;
            tx.send(MMsg::Refetch(slot));
        });
    }

    /// The pad's tile for slot `i`: its picture (if any), whether the slot is empty (the camera said so), and
    /// whether it's still being read (no picture yet: a spinner, not "Empty").
    pub fn pad_tile(&self, i: i32) -> (Option<&TextureHandle>, bool, bool) {
        let pic = self.pictures.get(&i).and_then(|t| t.as_ref());
        let (empty, loading) = match &self.presets {
            Some(list) => {
                let saved = list.iter().any(|p| p.id == i && p.enabled);
                (!saved, saved && pic.is_none() && !self.fresh.contains(&i))
            }
            None => (false, pic.is_none() && self.presets_error.is_none()),
        };
        (pic, empty, loading)
    }

    fn pad_ms(&self) -> u128 { self.pad_at.map(|t| t.elapsed().as_millis()).unwrap_or(0) }

    fn say(&mut self, s: impl Into<String>) { self.note = Some((s.into(), Instant::now())); }

    /// A setting's value: reported by the camera, else pending, else last set here, else `default`.
    fn value(&self, m: &Model, key: &'static str, reported: Option<i64>, default: Option<i64>) -> (Option<i64>, bool) {
        if let Some(v) = self.pending.get(key) {
            return (Some(*v), false);
        }
        if let Some(v) = reported {
            return (Some(v), false);
        }
        match m.settings.ptz_pref(&self.sn, key) { Some(v) => (Some(v), false), None => (default, default.is_some()) }
    }

    fn write(&mut self, op: PtzOp, key: Option<(&'static str, i64)>, label: String) {
        if let Some((k, v)) = key {
            self.pending.insert(k, v);
        }
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            let ok = b.ptz(&sn, op).await.map(|_| label.clone()).map_err(|e| format!("{label}: {e}"));
            tx.send(MMsg::Wrote { key, ok });
        });
    }

    fn next_picture(&mut self) {
        if self.picture_busy {
            return;
        }
        let Some(id) = self.picture_queue.pop_front() else { return };
        self.picture_busy = true;
        let (b, sn, tx, cache) = (self.backend.clone(), self.sn.clone(), self.tx.clone(), self.cache.clone());
        rt::spawn(async move {
            let img = match b.preset_picture(&sn, id).await {
                Ok(Some(p)) => rt::blocking(move || {
                    // Kept on disk too, so the pad shows it at once next time.
                    cache.save_preset_picture(&sn, id, &p.jpeg);
                    crate::jpeg::decode(&p.jpeg, 320, crate::jpeg::Keep::Whole)
                })
                .await
                .flatten(),
                _ => None,
            };
            tx.send(MMsg::Picture(id, img));
        });
    }

    pub fn poll(&mut self, ui: &Ui, m: &mut Model, ctl: &mut Controller) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                MMsg::Presets(Ok(list)) => {
                    m.log(&format!("[presets] list ({} saved) at {} ms", list.iter().filter(|p| p.enabled).count(), self.pad_ms()));
                    // Pictures for the saved slots not read from the camera yet this visit (one at a time; kept while
                    // the player lives). Slots now empty lose their old picture, here and on disk.
                    for p in list.iter().filter(|p| p.enabled) {
                        if !self.fresh.contains(&p.id) && !self.picture_queue.contains(&p.id) {
                            self.picture_queue.push_back(p.id);
                        }
                    }
                    self.pictures.retain(|id, _| list.iter().any(|p| p.id == *id && p.enabled));
                    for i in 0..4 {
                        if !list.iter().any(|p| p.id == i && p.enabled) {
                            self.cache.remove_preset_picture(&self.sn, i);
                        }
                    }
                    self.presets = Some(list);
                    self.presets_error = None;
                }
                MMsg::Presets(Err(e)) => self.presets_error = Some(e),
                MMsg::Picture(id, img) => {
                    m.log(&format!("[presets] picture {id} from the camera at {} ms ({})", self.pad_ms(), if img.is_some() { "ok" } else { "none" }));
                    self.picture_busy = false;
                    self.fresh.insert(id);
                    let tex = img.map(|i| ui.ctx().load_texture(format!("preset-{}-{id}", self.sn), i, egui::TextureOptions::LINEAR));
                    // (A read that failed keeps the picture from disk, if there is one.)
                    if tex.is_some() || !matches!(self.pictures.get(&id), Some(Some(_))) {
                        self.pictures.insert(id, tex);
                    }
                }
                MMsg::Cached(id, img) => {
                    m.log(&format!("[presets] picture {id} from disk at {} ms", self.pad_ms()));
                    if !self.fresh.contains(&id) {
                        let tex = ui.ctx().load_texture(format!("preset-{}-{id}", self.sn), img, egui::TextureOptions::LINEAR);
                        self.pictures.insert(id, Some(tex));
                    }
                }
                MMsg::Refetch(id) => {
                    self.fresh.remove(&id);
                    if !self.picture_queue.contains(&id) {
                        self.picture_queue.push_back(id);
                    }
                }
                MMsg::HomeSet(id) => {
                    ctl.mark_ptz_away(m, false); // parked on the new home
                    self.say(format!("Preset {} is now home.", id + 1));
                }
                MMsg::Reported(s) => self.reported = s,
                MMsg::Wrote { key, ok } => {
                    if let Some((k, v)) = key {
                        self.pending.remove(k);
                        if ok.is_ok() {
                            m.settings.set_ptz_pref(&self.sn, k, v);
                        }
                    }
                    match ok { Ok(s) | Err(s) => self.say(s) }
                }
                MMsg::Note(s) => self.say(s),
                MMsg::Calibrated(r) => {
                    self.calibrating = false;
                    ctl.unlock_moves();
                    self.say(match r {
                        Ok(c) if c.done => format!("Calibration done ({} s).", c.ms / 1000),
                        Ok(c) => format!("Calibration finished with code {}.", c.code.map(|v| v.to_string()).unwrap_or_else(|| "?".into())),
                        Err(e) => format!("Calibration: {e}"),
                    });
                }
                MMsg::Refresh => {
                    // The slots' pictures may have changed (a delete, a new home): fetch them again (the old ones
                    // stay meanwhile; a deleted slot's goes with the fresh list).
                    self.fresh.clear();
                    self.picture_queue.clear();
                    self.load();
                }
            }
        }
        self.next_picture();
        if !self.calibrating && self.note.as_ref().map(|n| n.1.elapsed() > Duration::from_secs(8)).unwrap_or(false) {
            self.note = None;
        }
    }

    /// Draw the panel (when open) above `anchor` (the pad's top-right corner); `top`: how high it may reach.
    pub fn show(&mut self, ui: &Ui, m: &mut Model, ctl: &mut Controller, anchor: Pos2, top: f32) {
        self.poll(ui, m, ctl);
        if !self.open {
            return;
        }
        let max_h = (anchor.y - top - 8.0).max(160.0);
        let mut close = false;
        let id = Id::unique(("ptz-more", self.sn.as_str()));
        egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(Pos2::new(anchor.x, anchor.y - 8.0)).pivot(Align2::RIGHT_BOTTOM).constrain(true).show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, LINE))
                .corner_radius(14)
                .inner_margin(egui::Margin::symmetric(14, 12))
                .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 24, spread: 0, color: black(0x80) })
                .show(ui, |ui| {
                    ui.set_width(340.0);
                    let (hr, _) = ui.allocate_exact_size(Vec2::new(340.0, 28.0), Sense::hover());
                    text(ui, Pos2::new(hr.left(), hr.center().y), Align2::LEFT_CENTER, "More pan and tilt", bold(15.0), TEXT);
                    if icon_button(ui, Pos2::new(hr.right() - 14.0, hr.center().y), 28.0, Icon::Close, 13.0, MUTED, Id::unique("ptz-more-x"), true).on_hover_text("Close").clicked() {
                        close = true;
                    }
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().id_salt("ptz-more-scroll").max_height(max_h - 60.0).min_scrolled_height(max_h - 60.0).auto_shrink([false, true]).show(ui, |ui| {
                        ui.set_width(340.0);
                        self.body(ui, m, ctl);
                    });
                    if let Some(c) = self.confirm {
                        self.confirm_bar(ui, ctl, c);
                    } else if let Some((n, _)) = &self.note {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(egui::RichText::new(n).font(font(12.5)).color(Color32::from_rgb(0xC3, 0xC8, 0xD2))).wrap());
                    }
                });
        });
        if close || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.open = false;
            self.confirm = None;
        }
        if self.note.is_some() || self.picture_busy {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
    }

    /// A section caption with its 18 px icon (the switch rows' icon column).
    fn caption(ui: &mut Ui, icon: Icon, s: &str) {
        ui.add_space(8.0);
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
        icons::paint_at(ui.painter(), icon, Pos2::new(r.left() + 9.0, r.center().y), 18.0, MUTED);
        text(ui, Pos2::new(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, s, bold(12.0), MUTED);
        ui.add_space(2.0);
    }

    /// A row with its icon (18 px; accent while on), a label (and a note under it) and a switch; returns the new
    /// value when flipped.
    fn switch_row(ui: &mut Ui, icon: Option<Icon>, label: &str, sub: &str, on: bool, id: Id) -> Option<bool> {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), if sub.is_empty() { 34.0 } else { 44.0 }), Sense::hover());
        let ty = if sub.is_empty() { r.center().y } else { r.top() + 14.0 };
        if let Some(i) = icon {
            icons::paint_at(ui.painter(), i, Pos2::new(r.left() + 9.0, ty), 18.0, if on { ACCENT } else { MUTED });
        }
        let x = r.left() + if icon.is_some() { 28.0 } else { 0.0 };
        text(ui, Pos2::new(x, ty), Align2::LEFT_CENTER, label, font(14.0), TEXT);
        if !sub.is_empty() {
            text_clipped(ui, Pos2::new(x, r.top() + 32.0), Align2::LEFT_CENTER, sub, font(11.5), MUTED, r.right() - x - 60.0);
        }
        let sr = Rect::from_center_size(Pos2::new(r.right() - 26.0, r.center().y), Vec2::new(52.0, 30.0));
        if switch(ui, sr, on, id) { Some(!on) } else { None }
    }

    fn action_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, id: Id) -> bool {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
        let resp = click_enabled(ui, r, id, enabled);
        ui.painter().rect_filled(r, 9, if resp.hovered() { Color32::from_rgb(0x2A, 0x2F, 0x3A) } else { PANEL2 });
        icons::paint_at(ui.painter(), icon, Pos2::new(r.left() + 18.0, r.center().y), 18.0, if enabled { TEXT } else { MUTED });
        text(ui, Pos2::new(r.left() + 37.0, r.center().y), Align2::LEFT_CENTER, label, font(14.0), if enabled { TEXT } else { MUTED });
        resp.clicked()
    }

    fn body(&mut self, ui: &mut Ui, m: &mut Model, ctl: &mut Controller) {
        ui.spacing_mut().item_spacing.y = 4.0;
        // Turn speed.
        Self::caption(ui, Icon::Gauge, "Turn speed");
        let (speed, _) = self.value(m, "speed", self.reported.speed.map(|v| v as i64), None);
        if let Some(v) = segmented(ui, &SPEEDS, &speed.map(|v| v.to_string()).unwrap_or_default(), Id::unique("ptz-speed")) {
            let n: i64 = v.parse().unwrap_or(3);
            let label = SPEEDS.iter().find(|s| s.0 == v).map(|s| s.1).unwrap_or("");
            self.write(PtzOp::TurnSpeed(n as i32), Some(("speed", n)), format!("Turn speed: {label}."));
        }

        // The S4's own controls (tracking, linkage, calibration, cruise, default angle): built and measured on it alone.
        if ctl.dual_lens() { self.s4_extras(ui, m, ctl); }

        // Saved views.
        Self::caption(ui, Icon::Bookmark, "Saved views");
        match (&self.presets, &self.presets_error) {
            (None, Some(e)) => {
                ui.add(egui::Label::new(egui::RichText::new(format!("Couldn't list the presets: {e}")).font(font(12.5)).color(BAD)).wrap());
            }
            (None, None) => {
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
                spinner(ui, Pos2::new(r.left() + 10.0, r.center().y), 6.0, MUTED, 2.0);
            }
            (Some(list), _) => {
                let saved: Vec<PtzPreset> = list.iter().filter(|p| p.enabled).copied().collect();
                if saved.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new("No saved views yet: hold a preset on the pad to save one.").font(font(12.5)).color(MUTED)).wrap());
                }
                let gap = 8.0;
                let cw = (ui.available_width() - gap) / 2.0;
                let ch = cw * 9.0 / 16.0 + 30.0;
                for row in saved.chunks(2) {
                    let (rr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ch), Sense::hover());
                    for (k, p) in row.iter().enumerate() {
                        let r = Rect::from_min_size(Pos2::new(rr.left() + k as f32 * (cw + gap), rr.top()), Vec2::new(cw, ch));
                        self.preset_card(ui, ctl, p, r);
                    }
                    ui.add_space(gap - 4.0);
                }
            }
        }
    }

    /// Tracking, bullet→PTZ linkage, calibration, cruise and the return to a default angle: the S4's (eufy's T8172
    /// plugin); other pan/tilt cameras get the pad, zoom, turn speed and saved views only.
    fn s4_extras(&mut self, ui: &mut Ui, m: &mut Model, ctl: &mut Controller) {
        let rep = self.reported;
        let b = |v: Option<bool>| v.map(|x| x as i64);

        // Tracking.
        Self::caption(ui, Icon::Track, "Tracking");
        let (tracking, td) = self.value(m, "tracking", b(rep.tracking), Some(1));
        let (linkage, ld) = self.value(m, "linkage", b(rep.linkage), Some(0));
        let def = "eufy's default (the camera doesn't report it)";
        if let Some(v) = Self::switch_row(ui, Some(Icon::Track), "Auto-tracking", if td { def } else { "Follows a person it detects on its own" }, tracking == Some(1), Id::unique("ptz-track")) {
            self.write(PtzOp::Tracking(v), Some(("tracking", v as i64)), format!("Auto-tracking {}.", if v { "on" } else { "off" }));
        }
        if let Some(v) = Self::switch_row(ui, Some(Icon::Linkage), "Bullet → PTZ linkage", if ld { def } else { "Turns to what the wide lens detects" }, linkage == Some(1), Id::unique("ptz-link")) {
            self.write(PtzOp::Linkage(v), Some(("linkage", v as i64)), format!("Bullet → PTZ linkage {}.", if v { "on" } else { "off" }));
        }
        let cal_label = if self.calibrating { "Calibrating…" } else { "Calibrate pan/tilt" };
        if Self::action_button(ui, Icon::Wrench, cal_label, !self.calibrating, Id::unique("ptz-cal")) {
            self.confirm = Some(Confirm::Calibrate);
        }

        // Cruise.
        Self::caption(ui, Icon::Route, "Cruise");
        let (cruise, _) = self.value(m, "autoCruise", b(rep.auto_cruise), Some(0));
        if let Some(v) = Self::switch_row(ui, Some(Icon::Route), "Auto-cruise", "Tours the saved views on its own", cruise == Some(1), Id::unique("ptz-cruise")) {
            self.write(PtzOp::AutoCruise(v), Some(("autoCruise", v as i64)), format!("Auto-cruise {}.", if v { "on" } else { "off" }));
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let w = (ui.available_width() - 6.0) / 2.0;
            for (op, icon, label, id) in [(PtzOp::CruiseOnce, Icon::Play, "Play cruise route", "ptz-route"), (PtzOp::LookAround, Icon::Rotate, "Look around 360°", "ptz-360")] {
                let (r, _) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::hover());
                let resp = click(ui, r, Id::unique(id));
                ui.painter().rect_filled(r, 9, if resp.hovered() { Color32::from_rgb(0x2A, 0x2F, 0x3A) } else { PANEL2 });
                // The icon and the label, centred together.
                let x = r.center().x - (28.0 + text_width(ui, label, font(13.0))) / 2.0;
                icons::paint_at(ui.painter(), icon, Pos2::new(x + 9.0, r.center().y), 18.0, TEXT);
                text(ui, Pos2::new(x + 28.0, r.center().y), Align2::LEFT_CENTER, label, font(13.0), TEXT);
                if resp.clicked() {
                    ctl.ptz(op);
                    self.say(format!("{label}…"));
                }
            }
        });

        // Return to the default angle.
        Self::caption(ui, Icon::Home, "Return to default angle");
        let (back, _) = self.value(m, "defaultAngle", b(rep.default_angle), Some(0));
        if let Some(v) = Self::switch_row(ui, Some(Icon::Home), "Return when idle", "Goes back to the home view after a while", back == Some(1), Id::unique("ptz-back")) {
            self.write(PtzOp::DefaultAngle(v), Some(("defaultAngle", v as i64)), format!("Return to default angle {}.", if v { "on" } else { "off" }));
        }
        let (idle, _) = self.value(m, "idle", rep.idle_seconds.map(|v| v as i64), Some(60));
        if let Some(v) = segmented(ui, &IDLE, &idle.map(|v| v.to_string()).unwrap_or_default(), Id::unique("ptz-idle")) {
            let n: i64 = v.parse().unwrap_or(60);
            let label = IDLE.iter().find(|s| s.0 == v).map(|s| s.1).unwrap_or("");
            self.write(PtzOp::DefaultAngleIdle(n as i32), Some(("idle", n)), format!("Returns after {label} idle."));
        }
    }

    fn preset_card(&mut self, ui: &mut Ui, ctl: &mut Controller, p: &PtzPreset, r: Rect) {
        let pic = Rect::from_min_size(r.min, Vec2::new(r.width(), r.height() - 30.0));
        let resp = click(ui, pic, Id::unique(("ptz-shot", p.id))).on_hover_text(format!("Go to preset {}", p.id + 1));
        ui.painter().rect_filled(pic, 8, PANEL2);
        match self.pictures.get(&p.id) {
            Some(Some(tex)) => crate::home::paint_cover(ui, tex, pic, Color32::WHITE, egui::CornerRadius::same(8)),
            Some(None) => {
                icons::paint_at(ui.painter(), Icon::Camera, pic.center(), 22.0, MUTED);
            }
            None => spinner(ui, pic.center(), 7.0, MUTED, 2.0),
        }
        if resp.hovered() {
            ui.painter().rect_stroke(pic, 8, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
        }
        if resp.clicked() && ctl.go_to_preset(Some(p.id)) {
            self.say(format!("Moving to preset {}…", p.id + 1));
        }
        let bar = Rect::from_min_max(Pos2::new(r.left(), pic.bottom()), r.max);
        text(ui, Pos2::new(bar.left() + 2.0, bar.center().y), Align2::LEFT_CENTER, format!("#{}", p.id + 1), bold(13.0), TEXT);
        if p.is_default {
            let t = Rect::from_min_size(Pos2::new(bar.left() + 30.0, bar.center().y - 9.0), Vec2::new(40.0, 18.0));
            ui.painter().rect_filled(t, 9, alpha(ACCENT, 0.25));
            text(ui, t.center(), Align2::CENTER_CENTER, "home", bold(11.0), TEXT);
        } else if icon_button(ui, Pos2::new(bar.right() - 46.0, bar.center().y), 26.0, Icon::Home, 15.0, TEXT, Id::unique(("ptz-mkhome", p.id)), true).on_hover_text("Make this the home position").clicked() {
            self.make_home(ctl, p.id);
        }
        if icon_button(ui, Pos2::new(bar.right() - 14.0, bar.center().y), 26.0, Icon::Trash, 15.0, TEXT, Id::unique(("ptz-del", p.id)), true).on_hover_text("Delete preset").clicked() {
            self.confirm = Some(Confirm::Delete(p.id));
        }
    }

    /// The camera takes "home" from the preset it's parked on: go there, let it settle, then set it.
    fn make_home(&mut self, ctl: &mut Controller, id: i32) {
        let (moved_tx, moved) = tokio::sync::oneshot::channel();
        if !ctl.go_to_preset_then(Some(id), Some(moved_tx)) {
            return;
        }
        self.say(format!("Moving to preset {} to make it home…", id + 1));
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            // Only once the camera took the move: set after a move that failed, home would be wherever it stands.
            if moved.await != Ok(true) {
                tx.send(MMsg::Note(format!("Couldn't move to preset {}: home is unchanged.", id + 1)));
                return;
            }
            rt::sleep_ms(4000).await;
            match b.ptz(&sn, PtzOp::SetHomePreset(id)).await {
                Ok(()) => tx.send(MMsg::HomeSet(id)),
                Err(e) => tx.send(MMsg::Note(format!("Couldn't make preset {} home: {e}", id + 1))),
            }
            rt::sleep_ms(1500).await;
            tx.send(MMsg::Refresh);
        });
    }

    fn confirm_bar(&mut self, ui: &mut Ui, ctl: &mut Controller, c: Confirm) {
        ui.add_space(6.0);
        let q = match c {
            Confirm::Delete(id) => format!("Delete preset {}?", id + 1),
            Confirm::Calibrate => "Calibrate? The camera sweeps its motors for up to a minute.".to_string(),
        };
        ui.add(egui::Label::new(egui::RichText::new(q).font(bold(13.0)).color(TEXT)).wrap());
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let w = (ui.available_width() - 8.0) / 2.0;
            let (cr, _) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::hover());
            let cancel = click(ui, cr, Id::unique("ptz-confirm-no"));
            ui.painter().rect_filled(cr, 9, hover_tint(&cancel));
            ui.painter().rect_stroke(cr, 9, Stroke::new(1.0, LINE), StrokeKind::Inside);
            text(ui, cr.center(), Align2::CENTER_CENTER, "Cancel", bold(13.0), TEXT);
            let (or, _) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::hover());
            let ok = click(ui, or, Id::unique("ptz-confirm-yes"));
            let danger = matches!(c, Confirm::Delete(_));
            ui.painter().rect_filled(or, 9, if danger { BAD } else { ACCENT });
            text(ui, or.center(), Align2::CENTER_CENTER, if danger { "Delete" } else { "Calibrate" }, bold(13.0), Color32::WHITE);
            if cancel.clicked() {
                self.confirm = None;
            }
            if ok.clicked() {
                self.confirm = None;
                match c {
                    Confirm::Delete(id) => self.delete(id),
                    Confirm::Calibrate => self.calibrate(ctl),
                }
            }
        });
    }

    fn delete(&mut self, id: i32) {
        self.say(format!("Deleting preset {}…", id + 1));
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            match b.ptz(&sn, PtzOp::DeletePreset(id)).await {
                Ok(()) => tx.send(MMsg::Note(format!("Deleted preset {}.", id + 1))),
                Err(e) => tx.send(MMsg::Note(format!("Couldn't delete preset {}: {e}", id + 1))),
            }
            rt::sleep_ms(1500).await;
            tx.send(MMsg::Refresh);
        });
    }

    fn calibrate(&mut self, ctl: &mut Controller) {
        self.calibrating = true;
        ctl.lock_moves(75, "calibrating");
        self.say("Calibrating: the camera sweeps its motors for up to a minute…");
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            tx.send(MMsg::Calibrated(b.calibrate_ptz(&sn).await.map_err(|e| e.to_string())));
        });
    }
}
