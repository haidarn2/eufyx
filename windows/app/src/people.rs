//! People (read-only): the HomeBase's face roster, named people first, then the faces it has seen but nobody named
//! (newest first), each with its newest face picture. Click one to see their events. Names and pictures stay in
//! memory (never on disk, never in the log).

use std::collections::{HashMap, HashSet};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Ui, Vec2};
use eufy_core::{DeviceKind, Person};

use crate::app::Nav;
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::rt::{self, Tx};
use crate::theme::*;
use crate::widgets::*;

/// How many unnamed faces to show.
const STRANGERS: usize = 30;

enum PMsg {
    List(Result<Vec<Person>, String>),
    Picture(String, Option<egui::TextureHandle>),
}

pub struct PeopleUi {
    tx: Tx<PMsg>,
    rx: std::sync::mpsc::Receiver<PMsg>,
    /// The camera whose HomeBase is asked (any camera on it).
    via: Option<String>,
    list: Option<Vec<Person>>,
    error: Option<String>,
    loading: bool,
    pictures: HashMap<String, egui::TextureHandle>,
    asked: HashSet<String>,
}

impl PeopleUi {
    pub fn new(m: &Model) -> PeopleUi {
        let (tx, rx) = rt::channel(&m.ctx);
        let via = m.home.cameras.iter().find(|c| c.kind == DeviceKind::Camera && c.station_sn.as_deref().map(|s| s != c.sn).unwrap_or(false)).map(|c| c.sn.clone());
        let mut p = PeopleUi { tx, rx, via, list: None, error: None, loading: false, pictures: HashMap::new(), asked: HashSet::new() };
        p.load(m, false);
        p
    }

    fn load(&mut self, m: &Model, fresh: bool) {
        let Some(sn) = self.via.clone() else {
            self.error = Some("No HomeBase camera to ask".into());
            return;
        };
        self.loading = true;
        self.error = None;
        let (b, tx) = (m.backend.clone(), self.tx.clone());
        rt::spawn(async move { tx.send(PMsg::List(b.faces(&sn, fresh).await.map_err(|e| e.to_string()))) });
    }

    fn picture(&mut self, m: &Model, id: &str) -> Option<egui::TextureId> {
        if let Some(t) = self.pictures.get(id) {
            return Some(t.id());
        }
        let sn = self.via.clone()?;
        if self.asked.insert(id.to_string()) {
            let (b, tx, ctx, id) = (m.backend.clone(), self.tx.clone(), m.ctx.clone(), id.to_string());
            rt::spawn(async move {
                let tex = match b.face_picture(&sn, &id).await {
                    Ok(Some(p)) => rt::blocking(move || crate::jpeg::decode(&p.jpeg, 256, crate::jpeg::Keep::Whole)).await.flatten().map(|img| ctx.load_texture(format!("face-{id}"), img, egui::TextureOptions::LINEAR)),
                    _ => None,
                };
                tx.send(PMsg::Picture(id, tex));
            });
        }
        None
    }

    /// Returns where to go: back, or a person's events (id, label, when their faces were seen).
    pub fn show(&mut self, ui: &mut Ui, m: &mut Model, f5: bool) -> (Option<Nav>, Option<(String, String, Vec<String>)>) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                PMsg::List(r) => {
                    self.loading = false;
                    match r {
                        Ok(l) => self.list = Some(l),
                        Err(e) => self.error = Some(e),
                    }
                }
                PMsg::Picture(id, t) => {
                    if let Some(t) = t {
                        self.pictures.insert(id, t);
                    }
                }
            }
        }
        let (back, refresh) = page_header(ui, "People", true, true);
        if refresh || f5 {
            self.asked.clear();
            self.pictures.clear();
            self.load(m, true);
        }
        let mut pick = None;
        let list = self.list.clone();
        crate::homebase::page_column(ui, "people-scroll", |ui| {
            para(ui, "The faces your HomeBase recognises (named in the eufy app) and the ones it has seen without a name. Choose one to see their events.", 13.0, MUTED);
            ui.add_space(10.0);
            if let Some(e) = &self.error {
                para(ui, &format!("Couldn't read the faces: {e}"), 13.0, BAD);
            }
            let Some(list) = list else {
                if self.loading {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 60.0), Sense::hover());
                    spinner(ui, r.center(), 12.0, MUTED, 2.0);
                }
                return;
            };
            let named: Vec<&Person> = list.iter().filter(|p| !p.is_stranger()).collect();
            let strangers: Vec<&Person> = list.iter().filter(|p| p.is_stranger()).take(STRANGERS).collect();
            for (title, group) in [("Named", &named), ("Recently seen, unnamed", &strangers)] {
                ui.add_space(8.0);
                let (hr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
                text(ui, Pos2::new(hr.left() + 4.0, hr.center().y), Align2::LEFT_CENTER, title, bold(15.0), TEXT);
                ui.add_space(6.0);
                if group.is_empty() {
                    para(ui, "None", 13.0, MUTED);
                    continue;
                }
                let w = ui.available_width();
                let cols = ((w + 12.0) / (132.0 + 12.0)).floor().max(2.0) as usize;
                let cw = (w - 12.0 * (cols as f32 - 1.0)) / cols as f32;
                let ch = cw + 46.0;
                let rows = group.len().div_ceil(cols);
                let (area, _) = ui.allocate_exact_size(Vec2::new(w, rows as f32 * (ch + 12.0)), Sense::hover());
                for (i, p) in group.iter().enumerate() {
                    let r = Rect::from_min_size(Pos2::new(area.left() + (i % cols) as f32 * (cw + 12.0), area.top() + (i / cols) as f32 * (ch + 12.0)), Vec2::new(cw, ch));
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let resp = click(ui, r, Id::unique(("person", &p.id)));
                    ui.painter().rect_filled(r, 14, if resp.hovered() { Color32::from_rgb(0x1A, 0x1E, 0x25) } else { PANEL });
                    let pic = Rect::from_min_size(r.min + Vec2::new(8.0, 8.0), Vec2::splat(cw - 16.0));
                    ui.painter().rect_filled(pic, 10, PANEL2);
                    match p.has_picture.then(|| self.picture(m, &p.id)).flatten() {
                        Some(t) => {
                            ui.painter().add(egui::epaint::RectShape::filled(pic, 10, Color32::WHITE).with_texture(t, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))));
                        }
                        None => icons::paint_at(ui.painter(), Icon::Person, pic.center(), 40.0, MUTED),
                    }
                    let label = p.name.clone().unwrap_or_else(|| "Unnamed face".into());
                    text_clipped(ui, Pos2::new(r.left() + 10.0, pic.bottom() + 14.0), Align2::LEFT_CENTER, &label, bold(13.0), TEXT, cw - 20.0);
                    let seen = p.last_seen.as_deref().and_then(|t| chrono::NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok());
                    let sub = seen.map(|d| format!("seen {}", crate::util::short_date(d))).unwrap_or_else(|| crate::util::plural(p.faces, "face"));
                    text_clipped(ui, Pos2::new(r.left() + 10.0, pic.bottom() + 31.0), Align2::LEFT_CENTER, &sub, font(11.5), MUTED, cw - 20.0);
                    if resp.clicked() {
                        pick = Some((p.id.clone(), label, p.seen_at.clone()));
                    }
                }
            }
        });
        (back.then_some(Nav::Back), pick)
    }
}
