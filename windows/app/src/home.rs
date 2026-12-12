//! The Cameras tab (Android's HomeScreen.kt): a responsive grid of camera cards (latest picture, state, signal,
//! battery, the power switch, Live · Playback · Events), then the other devices. Drag a card to reorder (saved).

use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use eufy_core::{CameraState, Device, DeviceKind};

use crate::icons::{self, Icon};
use crate::model::Model;
use crate::theme::*;
use crate::widgets::*;

const WIRED_MODELS: [&str; 2] = ["T8172", "T8600"];

/// Where a click on the Cameras tab goes.
pub enum HomeAction {
    /// The player: (serial, "live" | "playback").
    Player(String, &'static str),
    /// The Events tab for a camera, from today.
    Events(String),
    Details(String),
    HomeBase(String),
    /// Live from several cameras at once.
    Grid,
    /// A smart lock's page.
    Lock(String),
}

#[derive(Clone, Copy)]
struct CardAction {
    tab: &'static str,
    label: &'static str,
    icon: Icon,
    primary: bool,
}

const LIVE: CardAction = CardAction { tab: "live", label: "Live", icon: Icon::Live, primary: true };
const PLAYBACK: CardAction = CardAction { tab: "playback", label: "Playback", icon: Icon::History, primary: false };
const EVENTS_PAGE: CardAction = CardAction { tab: "events", label: "Events", icon: Icon::Bell, primary: false };
const CLIPS: CardAction = CardAction { tab: "playback", label: "Events", icon: Icon::Bell, primary: false };

/// The card's buttons (Android's cardActions): on + 24/7: Live · Events (the Events page); on, events only: Live ·
/// Events (the player on the latest clip); off/offline: Playback if it records 24/7, else Events.
fn card_actions(on: bool, continuous: bool) -> Vec<CardAction> {
    match (on, continuous) {
        (true, true) => vec![LIVE, EVENTS_PAGE],
        (true, false) => vec![LIVE, CLIPS],
        (false, true) => vec![PLAYBACK],
        (false, false) => vec![CLIPS],
    }
}

/// The Other devices order: as dragged, then HomeBases, locks, others, by name. Indices into `devices`: it runs every
/// frame, so no copies of the devices, and each name is lowercased once.
fn sort_others(devices: &[Device], order: &[String]) -> Vec<usize> {
    let rank = |k: DeviceKind| match k { DeviceKind::HomeBase => 0, DeviceKind::Lock => 1, DeviceKind::Other => 2, DeviceKind::Camera => 3 };
    let mut v: Vec<usize> = (0..devices.len()).collect();
    v.sort_by_cached_key(|&i| (order.iter().position(|s| s == &devices[i].sn).unwrap_or(usize::MAX), rank(devices[i].kind), devices[i].name.to_lowercase()));
    v
}

/// The cameras in their order, as indices into `m.home.cameras`.
fn sorted_cameras(m: &Model) -> Vec<usize> {
    let order = m.settings.camera_order();
    let cams = &m.home.cameras;
    let mut v: Vec<usize> = (0..cams.len()).collect();
    v.sort_by_cached_key(|&i| (order.iter().position(|s| s == &cams[i].sn).unwrap_or(usize::MAX), cams[i].name.to_lowercase()));
    v
}

#[derive(Clone, Default)]
struct Drag {
    key: Option<String>,
}

pub fn show(ui: &mut Ui, m: &mut Model, updates: &mut crate::updates::Updater) -> Option<HomeAction> {
    let mut action = None;
    // Top bar: the mark, the name, the version (and an update when there is one), refresh.
    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
    brand_mark(ui, Rect::from_center_size(Pos2::new(bar.left() + 31.0, bar.center().y), Vec2::splat(30.0)));
    let w = wordmark(ui, Pos2::new(bar.left() + 56.0, bar.center().y), 16.0);
    updates.top_bar(ui, Pos2::new(bar.left() + 56.0 + w + 8.0, bar.center().y + 1.0));
    if icon_button(ui, Pos2::new(bar.right() - 28.0, bar.center().y), 40.0, Icon::Refresh, 20.0, TEXT, Id::unique("home-refresh"), true).on_hover_text(crate::util::REFRESH_HINT).clicked() {
        m.refresh(false);
    }
    if m.home.cameras.iter().filter(|d| d.state() == CameraState::On).count() >= 2
        && icon_button(ui, Pos2::new(bar.right() - 72.0, bar.center().y), 40.0, Icon::Grid, 20.0, TEXT, Id::unique("home-grid"), true).on_hover_text("Live from several cameras").clicked()
    {
        action = Some(HomeAction::Grid);
    }

    let cams = sorted_cameras(m);
    let others = sort_others(&m.home.others, &m.settings.other_order());
    let drag_id = Id::unique("home-drag");
    let mut drag: Drag = ui.data(|d| d.get_temp(drag_id)).unwrap_or_default();

    egui::ScrollArea::vertical().id_salt("home-scroll").auto_shrink(false).show(ui, |ui| {
        let pad = 16.0;
        let gap = 14.0;
        let full = ui.available_width();
        let inner = (full - pad * 2.0).max(200.0);
        let cols = (((inner + gap) / (300.0 + gap)).floor() as usize).max(1);
        let cw = (inner - gap * (cols as f32 - 1.0)) / cols as f32;
        let ch = cw * 9.0 / 16.0 + 46.0;
        ui.add_space(pad);
        // "Cameras", and how many.
        let (hr, _) = ui.allocate_exact_size(Vec2::new(full, 30.0), Sense::hover());
        text(ui, Pos2::new(hr.left() + pad, hr.center().y), Align2::LEFT_CENTER, "Cameras", bold(22.0), TEXT);
        if !m.home.cameras.is_empty() {
            text(ui, Pos2::new(hr.right() - pad, hr.center().y + 3.0), Align2::RIGHT_CENTER, crate::util::plural(m.home.cameras.len(), "camera"), font(13.0), MUTED);
        }
        ui.add_space(gap);
        if let Some(err) = m.home.error.clone() {
            let (r, _) = ui.allocate_exact_size(Vec2::new(full, 20.0), Sense::hover());
            text_clipped(ui, Pos2::new(r.left() + pad, r.center().y), Align2::LEFT_CENTER, &format!("Couldn't load devices: {err}"), font(13.0), BAD, inner);
            ui.add_space(8.0);
        }

        let grid = |ui: &mut Ui, n: usize, h: f32| -> Vec<Rect> {
            let rows = n.div_ceil(cols);
            let (area, _) = ui.allocate_exact_size(Vec2::new(full, rows as f32 * h + (rows.saturating_sub(1)) as f32 * gap), Sense::hover());
            (0..n).map(|i| {
                let (r, c) = (i / cols, i % cols);
                Rect::from_min_size(Pos2::new(area.left() + pad + c as f32 * (cw + gap), area.top() + r as f32 * (h + gap)), Vec2::new(cw, h))
            }).collect()
        };

        if m.home.loading && m.home.cameras.is_empty() {
            for r in grid(ui, 4, ch) {
                if ui.is_rect_visible(r) {
                    skeleton(ui, r);
                }
            }
        }

        let rects = grid(ui, cams.len(), ch);
        // Drag to reorder: the card under the pointer takes the dragged card's place.
        let pointer = ui.ctx().pointer_latest_pos();
        for (&i, r) in cams.iter().zip(rects.iter()) {
            let Some(d) = m.home.cameras.get(i) else { continue };
            let dragging = drag.key.as_deref() == Some(d.sn.as_str());
            let resp = ui.interact(*r, Id::unique(("card-drag", &d.sn)), Sense::drag());
            if resp.drag_started() {
                drag.key = Some(d.sn.clone());
            }
            if ui.is_rect_visible(*r) {
                // A copy of only the cards on screen: the card's controls can change the model.
                let d = d.clone();
                if let Some(a) = camera_card(ui, m, &d, *r, dragging) {
                    action = Some(a);
                }
            }
        }
        if let (Some(key), Some(p)) = (drag.key.clone(), pointer) {
            let cs = &m.home.cameras;
            let sn = |i: usize| cs.get(i).map_or("", |d| d.sn.as_str());
            if cams.iter().any(|&i| sn(i) == key) {
                if let Some(over) = cams.iter().zip(rects.iter()).find(|(&i, r)| sn(i) != key && r.contains(p)).map(|(&i, _)| sn(i).to_string()) {
                    let mut order: Vec<String> = cams.iter().map(|&i| sn(i).to_string()).collect();
                    let i = order.iter().position(|s| *s == key).unwrap();
                    let j = order.iter().position(|s| *s == over).unwrap();
                    let k = order.remove(i);
                    order.insert(j, k);
                    m.settings.set_camera_order(&order);
                }
            }
        }

        if !others.is_empty() {
            ui.add_space(gap + 8.0);
            let (r, _) = ui.allocate_exact_size(Vec2::new(full, 22.0), Sense::hover());
            text(ui, Pos2::new(r.left() + pad, r.center().y), Align2::LEFT_CENTER, "Other devices", bold(15.0), TEXT);
            ui.add_space(gap);
            let rects = grid(ui, others.len(), 62.0);
            let os = &m.home.others;
            for (&i, r) in others.iter().zip(rects.iter()) {
                let Some(d) = os.get(i) else { continue };
                let k = format!("o{}", d.sn);
                let resp = ui.interact(*r, Id::unique(("tile-drag", &d.sn)), Sense::drag());
                if resp.drag_started() {
                    drag.key = Some(k.clone());
                }
                if device_tile(ui, d, *r, drag.key.as_deref() == Some(k.as_str())) {
                    action = Some(if d.kind == DeviceKind::Lock { HomeAction::Lock(d.sn.clone()) } else { HomeAction::HomeBase(d.sn.clone()) });
                }
            }
            if let (Some(key), Some(p)) = (drag.key.clone(), pointer) {
                if let Some(sn) = key.strip_prefix('o') {
                    let osn = |i: usize| os.get(i).map_or("", |d| d.sn.as_str());
                    if let Some(over) = others.iter().zip(rects.iter()).find(|(&i, r)| osn(i) != sn && r.contains(p)).map(|(&i, _)| osn(i).to_string()) {
                        let mut order: Vec<String> = others.iter().map(|&i| osn(i).to_string()).collect();
                        let i = order.iter().position(|s| s == sn).unwrap();
                        let j = order.iter().position(|s| *s == over).unwrap();
                        let k = order.remove(i);
                        order.insert(j, k);
                        m.settings.set_other_order(&order);
                    }
                }
            }
        }
        ui.add_space(pad + 8.0);
    });
    if drag.key.is_some() && !ui.input(|i| i.pointer.primary_down()) {
        drag.key = None;
    }
    if drag.key.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    ui.data_mut(|d| d.insert_temp(drag_id, drag));
    action
}

fn skeleton(ui: &Ui, r: Rect) {
    ui.painter().rect_filled(r, 14, PANEL);
    let pic = Rect::from_min_size(r.min, Vec2::new(r.width(), r.width() * 9.0 / 16.0));
    let p = ui.painter().with_clip_rect(r);
    let _ = p;
    shimmer(ui, pic.shrink(1.0), 13);
    shimmer(ui, Rect::from_min_size(Pos2::new(r.left() + 14.0, pic.bottom() + 12.0), Vec2::new(140.0, 10.0)), 5);
    shimmer(ui, Rect::from_min_size(Pos2::new(r.left() + 14.0, pic.bottom() + 28.0), Vec2::new(90.0, 6.0)), 3);
    ui.painter().rect_stroke(r, 14, Stroke::new(1.0, LINE), StrokeKind::Inside);
}

/// Paint `tex` cropped to fill `rect` (ContentScale.Crop, aligned to the top).
pub fn paint_cover(ui: &Ui, tex: &egui::TextureHandle, rect: Rect, tint: Color32, radius: egui::CornerRadius) {
    let [w, h] = tex.resolution();
    let ia = w as f32 / h.max(1) as f32;
    let ra = rect.width() / rect.height().max(1.0);
    let uv = if ia > ra {
        let f = ra / ia;
        Rect::from_min_max(Pos2::new((1.0 - f) / 2.0, 0.0), Pos2::new((1.0 + f) / 2.0, 1.0))
    } else {
        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, ia / ra))
    };
    let shape = egui::epaint::RectShape::filled(rect, radius, tint).with_texture(tex.id(), uv);
    ui.painter().add(shape);
}

fn camera_card(ui: &mut Ui, m: &mut Model, d: &Device, r: Rect, dragging: bool) -> Option<HomeAction> {
    let mut out = None;
    let state = d.state();
    let off = state != CameraState::On;
    let p = ui.painter().clone();
    p.rect_filled(r, 14, PANEL);
    let pic = Rect::from_min_size(r.min, Vec2::new(r.width(), r.width() * 9.0 / 16.0));
    let top_r = egui::CornerRadius { nw: 14, ne: 14, sw: 0, se: 0 };
    p.rect_filled(pic, top_r, Color32::from_rgb(0x0A, 0x0B, 0x0E));
    let pr = click(ui, pic, Id::unique(("card-pic", &d.sn)));
    if let Some(cp) = m.home.pictures.get(&d.sn) {
        let tint = if off { Color32::from_gray(110) } else if pr.hovered() { Color32::from_gray(255) } else { Color32::from_gray(238) };
        paint_cover(ui, &cp.tex, pic, tint, top_r);
        if off {
            // Off or offline: the picture fades back.
            p.rect_filled(pic, top_r, Color32::from_rgba_unmultiplied(0x0C, 0x0E, 0x12, 0x8C));
        }
    } else if m.home.no_picture.contains(&d.sn) {
        text(ui, pic.center(), Align2::CENTER_CENTER, "No picture yet", font(12.0), MUTED);
    } else {
        shimmer(ui, pic, 0);
    }
    if pr.clicked() {
        out = Some(HomeAction::Player(d.sn.clone(), if off { "playback" } else { "live" }));
    }
    // Top shade, the state badge and the power switch.
    vgradient(ui, Rect::from_min_size(pic.min, Vec2::new(pic.width(), 52.0)), black(0x73), Color32::TRANSPARENT);
    if off {
        let (label, col) = if state == CameraState::Offline { ("Offline", Color32::from_rgb(0xFF, 0x8A, 0x83)) } else { ("Off", Color32::from_rgb(0xC7, 0xCC, 0xD6)) };
        let tw = text_width(ui, label, bold(11.0));
        let br = Rect::from_min_size(pic.min + Vec2::new(10.0, 10.0), Vec2::new(tw + 16.0, 20.0));
        p.rect_filled(br, 6, Color32::from_rgba_unmultiplied(0x14, 0x16, 0x1C, 0xBF));
        text(ui, br.center(), Align2::CENTER_CENTER, label, bold(11.0), col);
    } else if crate::settings_device::detection_off(&d.sn) {
        // Detection switched off from the card (or the camera's page): the camera is on but won't record events.
        let tw = text_width(ui, "Detection off", bold(11.0));
        let br = Rect::from_min_size(pic.min + Vec2::new(10.0, 10.0), Vec2::new(tw + 16.0, 20.0));
        p.rect_filled(br, 6, WARN);
        text(ui, br.center(), Align2::CENTER_CENTER, "Detection off", bold(11.0), Color32::from_rgb(0x1A, 0x13, 0x00));
    }
    if d.can_switch_power() && state != CameraState::Offline {
        power_switch(ui, m, d, Pos2::new(pic.right() - 10.0, pic.top() + 22.0), state == CameraState::On);
    }
    // Live · Playback · Events along the foot of the picture.
    let foot = Rect::from_min_max(Pos2::new(pic.left(), pic.bottom() - 56.0), pic.max);
    vgradient(ui, foot, Color32::TRANSPARENT, black(0x8C));
    let acts = card_actions(!off, m.records_continuously(&d.sn));
    if let Some(t) = card_pills(ui, &acts, Rect::from_min_max(Pos2::new(pic.left() + 10.0, pic.bottom() - 42.0), Pos2::new(pic.right() - 10.0, pic.bottom() - 10.0)), &d.sn) {
        out = Some(match t {
            "events" => HomeAction::Events(d.sn.clone()),
            t => HomeAction::Player(d.sn.clone(), if t == "live" { "live" } else { "playback" }),
        });
    }
    // The name row.
    let y = pic.bottom() + 23.0;
    let dot = match state { CameraState::On => OK, CameraState::Off => Color32::from_rgb(0x59, 0x60, 0x6E), CameraState::Offline => BAD };
    p.circle_filled(Pos2::new(r.left() + 17.5, y), 3.5, dot);
    let mut right = r.right() - 14.0;
    if WIRED_MODELS.iter().any(|w| d.model.starts_with(w)) {
        icons::paint_at(&p, Icon::Plug, Pos2::new(right - 8.0, y), 16.0, MUTED);
        right -= 26.0;
    } else if let Some(b) = d.battery() {
        let w = text_width(ui, &format!("{b}%"), font(12.0)) + 25.0;
        battery(ui, Pos2::new(right - w, y), b);
        right -= w + 10.0;
    }
    if state == CameraState::Offline {
        wifi_bars(ui, Rect::from_center_size(Pos2::new(right - 7.5, y), Vec2::splat(15.0)), None);
        right -= 25.0;
    } else if !off {
        if let Some(rssi) = d.wifi_rssi().filter(|v| *v > -100) {
            wifi_bars(ui, Rect::from_center_size(Pos2::new(right - 7.5, y), Vec2::splat(15.0)), Some(rssi));
            right -= 25.0;
        }
    }
    // Snooze this camera's notifications (a bell; struck through while snoozed).
    if state != CameraState::Offline && crate::settings_device::snooze_bell(ui, m, &d.sn, Pos2::new(right - 11.0, y)) {
        right -= 28.0;
    }
    // Motion detection on/off in one click (a walking figure; amber and struck through while off).
    if state != CameraState::Offline && crate::settings_device::motion_button(ui, m, &d.sn, Pos2::new(right - 11.0, y), r) {
        right -= 28.0;
    }
    let name_x = r.left() + 28.0;
    let nw = text_width(ui, &d.name, bold(14.5)).min(right - name_x - 4.0);
    let nr = Rect::from_min_size(Pos2::new(name_x - 3.0, y - 12.0), Vec2::new(nw + 6.0, 24.0));
    let resp = click(ui, nr, Id::unique(("card-name", &d.sn))).on_hover_text("Camera details");
    if resp.hovered() {
        p.rect_filled(nr, 6, white(0x10));
    }
    text_clipped(ui, Pos2::new(name_x, y), Align2::LEFT_CENTER, &d.name, bold(14.5), TEXT, right - name_x - 4.0);
    if resp.clicked() {
        out = Some(HomeAction::Details(d.sn.clone()));
    }
    p.rect_stroke(r, 14, Stroke::new(if dragging { 2.0 } else { 1.0 }, if dragging { ACCENT } else { LINE }), StrokeKind::Inside);
    out
}

/// Equal-width pills, centred; Live white. When the card is too narrow, Live keeps its label, the rest go icon-only.
fn card_pills(ui: &Ui, acts: &[CardAction], area: Rect, sn: &str) -> Option<&'static str> {
    let f = bold(13.0);
    let labelled = |a: &CardAction| text_width(ui, a.label, f.clone()) + 24.0 + 20.0;
    let n = acts.len() as f32;
    let gap = 8.0;
    let need = acts.iter().map(labelled).fold(0.0, f32::max);
    let each = ((area.width() - gap * (n - 1.0)) / n).min(132.0);
    let all = acts.len() == 1 || each >= need;
    let widths: Vec<f32> = acts.iter().map(|a| if all { each.max(need) } else if a.primary { labelled(a) } else { 44.0 }).collect();
    let total: f32 = widths.iter().sum::<f32>() + gap * (n - 1.0);
    let mut x = area.center().x - total / 2.0;
    let mut out = None;
    for (a, w) in acts.iter().zip(widths) {
        let r = Rect::from_min_size(Pos2::new(x, area.center().y - 16.0), Vec2::new(w, 32.0));
        let resp = click(ui, r, Id::unique(("pill", sn, a.tab, a.label)));
        let fg = if a.primary { Color32::from_rgb(0x11, 0x11, 0x11) } else { Color32::WHITE };
        let bg = if a.primary { if resp.hovered() { Color32::from_gray(225) } else { Color32::WHITE } } else if resp.hovered() { white(0x60) } else { white(0x40) };
        ui.painter().rect_filled(r, 16, bg);
        let show_label = all || a.primary;
        if show_label {
            let tw = text_width(ui, a.label, f.clone());
            let x0 = r.center().x - (tw + 20.0) / 2.0;
            icons::paint_at(ui.painter(), a.icon, Pos2::new(x0 + 7.5, r.center().y), 15.0, fg);
            text(ui, Pos2::new(x0 + 20.0, r.center().y), Align2::LEFT_CENTER, a.label, f.clone(), fg);
        } else {
            icons::paint_at(ui.painter(), a.icon, r.center(), 15.0, fg);
        }
        let resp = if show_label { resp } else { resp.on_hover_text(a.label) };
        if resp.clicked() {
            out = Some(a.tab);
        }
        x += w + gap;
    }
    out
}

#[derive(Clone, Default)]
struct PowerUi {
    confirming_since: Option<f64>,
}

/// Android's PowerSwitch: a capsule over the picture's top-right corner; one click switches it either way. A spinner
/// while the HomeBase works on it; "Couldn't switch" in a pill beside it for a few seconds after a failure.
fn power_switch(ui: &mut Ui, m: &mut Model, d: &Device, right_center: Pos2, on: bool) {
    let id = Id::unique(("power", &d.sn));
    let mut st: PowerUi = ui.data(|x| x.get_temp(id)).unwrap_or_default();
    let now = ui.input(|i| i.time);
    let pending = m.power_pending.get(&d.sn).copied();
    let busy = pending.is_some();
    let shown = pending.unwrap_or(on);
    if let Some(t) = st.confirming_since {
        if now - t > 4.0 || !on || busy {
            st.confirming_since = None;
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }
    let failed = m.power_failed.get(&d.sn).map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false);
    if failed {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    let track = Rect::from_min_size(Pos2::new(right_center.x - 46.0, right_center.y - 13.0), Vec2::new(46.0, 26.0));
    let resp = click_enabled(ui, track.expand(5.0), id.with("sw"), !busy).on_hover_text(format!("{} power", d.name));
    let t = ui.ctx().animate_bool_with_time(id.with("knob"), shown, 0.15);
    let track_col = lerp_color(Color32::from_rgba_unmultiplied(0x0F, 0x11, 0x16, 0x8C), Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0xF2), t);
    ui.painter().rect_filled(track, 13, track_col);
    ui.painter().rect_stroke(track, 13, Stroke::new(1.0, if resp.hovered() { white(0x80) } else { white(0x40) }), StrokeKind::Inside);
    let kx = track.left() + 13.0 + t * 20.0;
    let kc = Pos2::new(kx, track.center().y);
    ui.painter().circle_filled(kc, 10.0, if shown { Color32::from_rgb(0x15, 0x18, 0x1E) } else { Color32::from_rgb(0xC7, 0xCC, 0xD6) });
    let glyph = if shown { Color32::WHITE } else { Color32::from_rgb(0x59, 0x60, 0x6E) };
    if busy {
        spinner(ui, kc, 5.0, glyph, 1.8);
    } else {
        icons::paint_at(ui.painter(), Icon::Power, kc, 13.0, glyph);
    }
    if resp.clicked() {
        // One click either way (no "Turn off" question).
        st.confirming_since = None;
        m.set_power(&d.sn, !on);
    }
    // The pill to its left.
    if (st.confirming_since.is_some() || failed) && !busy {
        let asking = st.confirming_since.is_some();
        let label = if asking { "Turn off" } else { "Couldn't switch" };
        let tw = text_width(ui, label, bold(12.0));
        let w = tw + 22.0 + if asking { 18.0 } else { 0.0 };
        let pr = Rect::from_min_size(Pos2::new(track.left() - 8.0 - w, track.top()), Vec2::new(w, 26.0));
        let presp = click_enabled(ui, pr, id.with("pill"), asking);
        let bg = if asking { if presp.hovered() { Color32::from_rgb(0xF0, 0x5F, 0x57) } else { Color32::from_rgba_unmultiplied(0xE5, 0x53, 0x4B, 0xE6) } } else { Color32::from_rgba_unmultiplied(0x14, 0x16, 0x1C, 0xBF) };
        ui.painter().rect_filled(pr, 13, bg);
        ui.painter().rect_stroke(pr, 13, Stroke::new(1.0, white(if asking { 0x59 } else { 0x40 })), StrokeKind::Inside);
        let mut x = pr.left() + 11.0;
        if asking {
            icons::paint_at(ui.painter(), Icon::Power, Pos2::new(x + 6.5, pr.center().y), 13.0, Color32::WHITE);
            x += 18.0;
        }
        text(ui, Pos2::new(x, pr.center().y), Align2::LEFT_CENTER, label, bold(12.0), if asking { Color32::WHITE } else { Color32::from_rgb(0xFF, 0x8A, 0x83) });
        if presp.clicked() && asking {
            st.confirming_since = None;
            m.set_power(&d.sn, false);
        }
    }
    let _ = Instant::now();
    ui.data_mut(|x| x.insert_temp(id, st));
}

fn device_tile(ui: &Ui, d: &Device, r: Rect, dragging: bool) -> bool {
    let clickable = d.kind == DeviceKind::HomeBase || d.kind == DeviceKind::Lock;
    let resp = if clickable { click(ui, r, Id::unique(("tile", &d.sn))) } else { ui.interact(r, Id::unique(("tile", &d.sn)), Sense::hover()) };
    ui.painter().rect_filled(r, 12, if clickable && resp.hovered() { Color32::from_rgb(0x1A, 0x1E, 0x25) } else { PANEL });
    ui.painter().rect_stroke(r, 12, Stroke::new(if dragging { 2.0 } else { 1.0 }, if dragging { ACCENT } else { LINE }), StrokeKind::Inside);
    let ib = Rect::from_min_size(Pos2::new(r.left() + 14.0, r.center().y - 18.0), Vec2::splat(36.0));
    // eufy's picture of the device when there's one for its model, else the generic icon in a box.
    if !crate::device_pics::paint(ui, &d.model, ib.expand(2.0)) {
        ui.painter().rect_filled(ib, 10, PANEL2);
        let (ic, tint) = match (d.kind, d.lock_state()) {
            (DeviceKind::Lock, Some(false)) => (Icon::Unlock, WARN),
            (DeviceKind::Lock, Some(true)) => (Icon::Lock, OK),
            (DeviceKind::Lock, None) => (Icon::Lock, Color32::from_rgb(0xB9, 0xC0, 0xCD)),
            _ => (Icon::Base, Color32::from_rgb(0xB9, 0xC0, 0xCD)),
        };
        icons::paint_at(ui.painter(), ic, ib.center(), 19.0, tint);
    }
    let x = ib.right() + 12.0;
    let maxw = r.right() - x - 34.0;
    text_clipped(ui, Pos2::new(x, r.center().y - 9.0), Align2::LEFT_CENTER, &d.name, bold(13.5), TEXT, maxw);
    let kind = match d.kind {
        DeviceKind::Lock => match d.lock_state() { Some(true) => "Locked".to_string(), Some(false) => "Unlocked".to_string(), None => "Smart lock".to_string() },
        DeviceKind::HomeBase => "HomeBase".to_string(),
        k => format!("{k:?}").to_lowercase(),
    };
    let mut parts = vec![kind];
    if !d.model.is_empty() {
        parts.push(d.model.clone());
    }
    if let Some(b) = d.battery() {
        parts.push(format!("{b}%"));
    }
    text_clipped(ui, Pos2::new(x, r.center().y + 9.0), Align2::LEFT_CENTER, &parts.join(" · "), font(12.0), MUTED, maxw);
    if clickable {
        icons::paint_at(ui.painter(), Icon::Right, Pos2::new(r.right() - 20.0, r.center().y), 18.0, MUTED);
    }
    clickable && resp.clicked()
}
