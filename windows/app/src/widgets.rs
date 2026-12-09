//! Drawing helpers shared by the screens: text, hover-aware clickable areas, pills, chips, segmented controls,
//! switches, spinners, the shimmer, cards and info rows. Everything is painted directly (the Android look), with
//! hover states for the mouse.

use egui::{Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::icons::{self, Icon};
use crate::theme::{self, *};

pub fn font(size: f32) -> FontId { FontId::proportional(size) }
pub fn bold(size: f32) -> FontId { theme::semibold(size) }

pub fn white(a: u8) -> Color32 { Color32::from_white_alpha(a) }
pub fn black(a: u8) -> Color32 { Color32::from_black_alpha(a) }
/// A colour with its alpha scaled (0..1).
pub fn alpha(c: Color32, a: f32) -> Color32 { c.gamma_multiply(a) }

pub fn text_width(ui: &Ui, s: &str, f: FontId) -> f32 { ui.painter().layout_no_wrap(s.to_string(), f, Color32::WHITE).size().x }

/// Paint text; returns its rect.
pub fn text(ui: &Ui, pos: Pos2, align: Align2, s: impl ToString, f: FontId, color: Color32) -> Rect { ui.painter().text(pos, align, s, f, color) }

/// Paint `s` cut to `max_w` with an ellipsis.
pub fn text_clipped(ui: &Ui, pos: Pos2, align: Align2, s: &str, f: FontId, color: Color32, max_w: f32) -> Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(s.to_string(), f, color);
    job.wrap = egui::text::TextWrapping { max_width: max_w.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = ui.painter().layout_job(job);
    let r = align.anchor_size(pos, g.size());
    ui.painter().galley(r.min, g, color);
    r
}

/// Wrapped text laid out in `ui` (allocates its height).
pub fn para(ui: &mut Ui, s: &str, size: f32, color: Color32) {
    let w = ui.available_width();
    let g = ui.painter().layout(s.to_string(), font(size), color, w);
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, g.size().y), Sense::hover());
    ui.painter().galley(r.min, g, color);
}

/// A clickable area: pointing-hand cursor on hover.
pub fn click(ui: &Ui, rect: Rect, id: Id) -> Response {
    let r = ui.interact(rect, id, Sense::click());
    if r.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    r
}

pub fn click_enabled(ui: &Ui, rect: Rect, id: Id, enabled: bool) -> Response {
    let r = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    if enabled && r.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    r
}

/// The background tint for a hovered / pressed control.
pub fn hover_tint(r: &Response) -> Color32 {
    if r.is_pointer_button_down_on() {
        white(0x22)
    } else if r.hovered() {
        white(0x14)
    } else {
        Color32::TRANSPARENT
    }
}

/// A round icon button (hover: a soft disc).
pub fn icon_button(ui: &Ui, center: Pos2, size: f32, icon: Icon, icon_size: f32, color: Color32, id: Id, enabled: bool) -> Response {
    let rect = Rect::from_center_size(center, Vec2::splat(size));
    let r = click_enabled(ui, rect, id, enabled);
    if enabled {
        ui.painter().circle_filled(center, size / 2.0, hover_tint(&r));
    }
    icons::paint_at(ui.painter(), icon, center, icon_size, if enabled { color } else { alpha(color, 0.3) });
    r
}

/// A round icon button over video: a see-through dark disc with a light edge.
pub fn glass_button(ui: &Ui, center: Pos2, size: f32, icon: Icon, icon_size: f32, id: Id) -> Response {
    let rect = Rect::from_center_size(center, Vec2::splat(size));
    let r = click(ui, rect, id);
    let fill = if r.hovered() { black(0x80) } else { black(0x59) };
    ui.painter().circle_filled(center, size / 2.0, fill);
    ui.painter().circle_stroke(center, size / 2.0 - 0.5, Stroke::new(1.0, white(0x33)));
    icons::paint_at(ui.painter(), icon, center, icon_size, Color32::WHITE);
    r
}

/// A spinner (an arc turning): asks for the next frame while shown.
pub fn spinner(ui: &Ui, center: Pos2, radius: f32, color: Color32, width: f32) {
    let t = ui.input(|i| i.time) as f32;
    let start = t * 5.0;
    let sweep = 4.2 + (t * 2.0).sin() * 0.6;
    let n = 24;
    let pts: Vec<Pos2> = (0..=n).map(|k| {
        let a = start + sweep * k as f32 / n as f32;
        center + Vec2::new(a.cos(), a.sin()) * radius
    }).collect();
    ui.painter().add(egui::Shape::line(pts, Stroke::new(width, color)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
}

/// The loading shimmer (Android's Shimmer): a soft band sweeping across.
pub fn shimmer(ui: &Ui, rect: Rect, radius: u8) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect_filled(rect, CornerRadius::same(radius), Color32::from_rgb(0x16, 0x19, 0x20));
    let t = (ui.input(|i| i.time) / 1.4).fract() as f32;
    let x = rect.left() + (t * 3.0 - 1.0) * rect.width();
    let band = rect.width() * 0.6;
    let n = 12;
    for k in 0..n {
        let f = k as f32 / n as f32;
        let a = (1.0 - (f * 2.0 - 1.0).abs()) * 0.55;
        let r = Rect::from_min_max(Pos2::new(x + band * f - band / 2.0, rect.top()), Pos2::new(x + band * (f + 1.0 / n as f32) - band / 2.0, rect.bottom()));
        p.rect_filled(r.intersect(rect), 0, alpha(Color32::from_rgb(0x1E, 0x22, 0x2B), a * 2.0));
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// A filter chip (Events): rounded, accent when selected; hover lightens.
pub fn chip(ui: &mut Ui, label: &str, selected: bool, icon: Option<(Icon, Color32)>, dropdown: bool, id: Id) -> Response {
    let f = if selected { bold(13.0) } else { font(13.0) };
    let tw = text_width(ui, label, f.clone());
    let w = 24.0 + tw + if icon.is_some() { 21.0 } else { 0.0 } + if dropdown { 18.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::hover());
    let r = click(ui, rect, id);
    let fill = if selected { alpha(ACCENT, 0.18) } else if r.hovered() { PANEL2 } else { PANEL };
    ui.painter().rect_filled(rect, 17, fill);
    ui.painter().rect_stroke(rect, 17, Stroke::new(1.0, if selected { alpha(ACCENT, 0.6) } else { LINE }), StrokeKind::Inside);
    let mut x = rect.left() + 12.0;
    if let Some((ic, c)) = icon {
        icons::paint_at(ui.painter(), ic, Pos2::new(x + 7.5, rect.center().y), 15.0, c);
        x += 21.0;
    }
    text(ui, Pos2::new(x, rect.center().y), Align2::LEFT_CENTER, label, f, if selected { TEXT } else { Color32::from_rgb(0xC3, 0xC8, 0xD2) });
    if dropdown {
        icons::paint_at(ui.painter(), Icon::Down, Pos2::new(rect.right() - 16.0, rect.center().y), 14.0, MUTED);
    }
    r
}

/// Segmented control; returns the value picked this frame.
pub fn segmented(ui: &mut Ui, options: &[(&str, &str)], selected: &str, id: Id) -> Option<String> {
    let f = bold(12.0);
    let widths: Vec<f32> = options.iter().map(|(_, l)| text_width(ui, l, f.clone()) + 20.0).collect();
    let total: f32 = widths.iter().sum::<f32>() + 4.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total, 28.0), Sense::hover());
    ui.painter().rect_filled(rect, 9, PANEL);
    ui.painter().rect_stroke(rect, 9, Stroke::new(1.0, LINE), StrokeKind::Inside);
    let mut x = rect.left() + 2.0;
    let mut picked = None;
    for (k, (value, label)) in options.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(x, rect.top() + 2.0), Vec2::new(widths[k], 24.0));
        let resp = click(ui, r, id.with(k));
        let on = *value == selected;
        let fill = if on { ACCENT } else if resp.hovered() { PANEL2 } else { Color32::TRANSPARENT };
        ui.painter().rect_filled(r, 7, fill);
        text(ui, r.center(), Align2::CENTER_CENTER, label, f.clone(), if on { Color32::WHITE } else { TEXT });
        if resp.clicked() && !on {
            picked = Some(value.to_string());
        }
        x += widths[k];
    }
    picked
}

/// A small chip button (speeds); returns clicked.
pub fn small_chip(ui: &mut Ui, label: &str, on: bool, id: Id) -> bool {
    let f = bold(12.0);
    let w = text_width(ui, label, f.clone()) + 16.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
    let r = click(ui, rect, id);
    let fill = if on { ACCENT } else if r.hovered() { Color32::from_rgb(0x2A, 0x2F, 0x3A) } else { PANEL2 };
    ui.painter().rect_filled(rect, 7, fill);
    text(ui, rect.center(), Align2::CENTER_CENTER, label, f, if on { Color32::WHITE } else { TEXT });
    r.clicked()
}

/// A Material-style switch (Settings toggles). Animated; returns clicked.
pub fn switch(ui: &Ui, rect: Rect, on: bool, id: Id) -> bool {
    let r = click(ui, rect, id);
    let t = ui.ctx().animate_bool_with_time(id.with("anim"), on, 0.15);
    let track = Rect::from_center_size(rect.center(), Vec2::new(44.0, 24.0));
    let fill = lerp_color(PANEL2, ACCENT, t);
    ui.painter().rect_filled(track, 12, fill);
    if t < 0.5 {
        ui.painter().rect_stroke(track, 12, Stroke::new(1.0, LINE), StrokeKind::Inside);
    }
    let x = track.left() + 12.0 + t * 20.0;
    let knob = if on { Color32::WHITE } else { MUTED };
    ui.painter().circle_filled(Pos2::new(x, track.center().y), if r.hovered() { 9.0 } else { 8.0 }, lerp_color(MUTED, knob, t.max(if on { 1.0 } else { 0.0 })));
    r.clicked()
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// A settings-style section: an upper-case title, then a rounded card holding `body`.
pub fn section<R>(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui) -> R) -> R { section_icon(ui, None, title, body) }

/// [`section`] with an 18 px muted icon before the title (every settings icon is 18 px, 10 px before its text).
pub fn section_icon<R>(ui: &mut Ui, icon: Option<Icon>, title: &str, body: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(18.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    if let Some(i) = icon {
        icons::paint_at(ui.painter(), i, Pos2::new(r.left() + 15.0, r.center().y), 18.0, MUTED);
    }
    let x = r.left() + if icon.is_some() { 34.0 } else { 6.0 };
    text(ui, Pos2::new(x, r.center().y), Align2::LEFT_CENTER, title.to_uppercase(), bold(12.0), MUTED);
    ui.add_space(8.0);
    card(ui, body)
}

/// A rounded panel with a border around `body` (full width).
pub fn card<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            body(ui)
        })
        .inner
}

pub fn row_divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(Rect::from_min_max(Pos2::new(r.left() + 14.0, r.top()), Pos2::new(r.right() - 14.0, r.bottom())), 0, LINE);
}

/// A label / value row; long values go under the label. Text is selectable (copy with Ctrl+C).
pub fn info_row(ui: &mut Ui, label: &str, value: &str, color: Option<Color32>, mono: bool) { info_row_icon(ui, None, false, label, value, color, mono) }

/// [`info_row`] with an 18 px muted icon in a 28 px slot before the label; `slot` keeps the slot (empty) when there's
/// no icon, so the labels of a card line up.
pub fn info_row_icon(ui: &mut Ui, icon: Option<Icon>, slot: bool, label: &str, value: &str, color: Option<Color32>, mono: bool) {
    let vf = if mono { FontId::monospace(12.0) } else { font(13.5) };
    let slot = slot || icon.is_some();
    let lead = |ui: &mut Ui| {
        if slot {
            let w = (28.0 - ui.spacing().item_spacing.x).max(18.0);
            let (r, _) = ui.allocate_exact_size(Vec2::new(w, 18.0), Sense::hover());
            if let Some(i) = icon {
                icons::paint_at(ui.painter(), i, Pos2::new(r.left() + 9.0, r.center().y), 18.0, MUTED);
            }
        }
    };
    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if value.chars().count() > 42 {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    lead(ui);
                    ui.add(egui::Label::new(egui::RichText::new(label).font(font(13.0)).color(MUTED)).selectable(false));
                });
                egui::Frame::new().inner_margin(egui::Margin { left: if slot { 28 } else { 0 }, ..Default::default() }).show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(value).font(vf).color(color.unwrap_or(TEXT))).wrap().selectable(true));
                });
            });
        } else {
            ui.horizontal(|ui| {
                lead(ui);
                ui.add(egui::Label::new(egui::RichText::new(label).font(font(13.5)).color(MUTED)).selectable(false));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(value).font(vf).color(color.unwrap_or(TEXT))).selectable(true));
                });
            });
        }
    });
}

/// A page header row: back (optional), title, refresh (optional). Returns (back clicked, refresh clicked).
pub fn page_header(ui: &mut Ui, title: &str, back: bool, refresh: bool) -> (bool, bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
    let mut x = rect.left() + 8.0;
    let mut b = false;
    if back {
        b = icon_button(ui, Pos2::new(x + 20.0, rect.center().y), 40.0, Icon::Back, 22.0, TEXT, Id::unique(("hdr-back", title)), true).on_hover_text("Back (Esc)").clicked();
        x += 44.0;
    } else {
        x += 12.0;
    }
    text(ui, Pos2::new(x, rect.center().y), Align2::LEFT_CENTER, title, bold(if back { 18.0 } else { 20.0 }), TEXT);
    let mut r = false;
    if refresh {
        r = icon_button(ui, Pos2::new(rect.right() - 28.0, rect.center().y), 40.0, Icon::Refresh, 20.0, TEXT, Id::unique(("hdr-refresh", title)), true).on_hover_text("Refresh (F5)").clicked();
    }
    (b, r)
}

/// The primary button (sign-in): full width, accent; a spinner while busy.
pub fn primary_button(ui: &mut Ui, label: &str, busy_label: &str, enabled: bool, busy: bool, id: Id) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::hover());
    let r = click_enabled(ui, rect, id, enabled && !busy);
    let fill = if !enabled && !busy { alpha(ACCENT, 0.35) } else if r.hovered() { Color32::from_rgb(0x65, 0x9B, 0xFF) } else { ACCENT };
    ui.painter().rect_filled(rect, 12, fill);
    if busy {
        let tw = text_width(ui, busy_label, bold(15.0));
        spinner(ui, Pos2::new(rect.center().x - tw / 2.0 - 14.0, rect.center().y), 7.0, Color32::WHITE, 2.0);
        text(ui, Pos2::new(rect.center().x + 6.0, rect.center().y), Align2::CENTER_CENTER, busy_label, bold(15.0), Color32::WHITE);
    } else {
        text(ui, rect.center(), Align2::CENTER_CENTER, label, bold(15.0), if enabled { Color32::WHITE } else { white(0x99) });
    }
    r.clicked()
}

pub fn secondary_button(ui: &mut Ui, label: &str, enabled: bool, id: Id) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
    let r = click_enabled(ui, rect, id, enabled);
    ui.painter().rect_filled(rect, 12, hover_tint(&r));
    text(ui, rect.center(), Align2::CENTER_CENTER, label, bold(14.0), if enabled { ACCENT } else { MUTED });
    r.clicked()
}

/// The signal meter: four bars; `None`: offline (none lit, and a cross).
pub fn wifi_bars(ui: &Ui, rect: Rect, rssi: Option<i64>) {
    let bars = match rssi { None => 0, Some(r) if r >= -50 => 4, Some(r) if r >= -60 => 3, Some(r) if r >= -70 => 2, Some(_) => 1 };
    let w = rect.width() / 4.0;
    for i in 0..4 {
        let h = rect.height() * (0.3 + 0.7 * (i + 1) as f32 / 4.0);
        let r = Rect::from_min_size(Pos2::new(rect.left() + i as f32 * w + w * 0.15, rect.bottom() - h), Vec2::new(w * 0.7, h));
        ui.painter().rect_filled(r, 1, alpha(MUTED, if i < bars { 1.0 } else { 0.28 }));
    }
    if rssi.is_none() {
        let c = Pos2::new(rect.left() + rect.width() * 0.3, rect.top() + rect.height() * 0.3);
        let r = rect.width() * 0.2;
        let s = Stroke::new(rect.width() * 0.11, MUTED);
        ui.painter().line_segment([c - Vec2::splat(r), c + Vec2::splat(r)], s);
        ui.painter().line_segment([c + Vec2::new(-r, r), c + Vec2::new(r, -r)], s);
    }
}

/// A battery glyph and its percentage; returns the width used.
pub fn battery(ui: &Ui, left_center: Pos2, pct: i64) -> f32 {
    let color = if pct <= 20 { WARN } else { MUTED };
    let body = Rect::from_min_size(Pos2::new(left_center.x, left_center.y - 5.0), Vec2::new(15.0, 10.0));
    ui.painter().rect_stroke(body, 3, Stroke::new(1.6, color), StrokeKind::Inside);
    ui.painter().rect_filled(Rect::from_min_size(Pos2::new(body.right() + 0.5, left_center.y - 2.0), Vec2::new(1.6, 4.0)), 0, color);
    let inner = (body.width() - 5.0) * (pct.clamp(0, 100) as f32 / 100.0);
    ui.painter().rect_filled(Rect::from_min_size(body.min + Vec2::new(2.5, 2.5), Vec2::new(inner.max(1.0), body.height() - 5.0)), 0, color);
    let r = text(ui, Pos2::new(body.right() + 6.0, left_center.y), Align2::LEFT_CENTER, format!("{pct}%"), font(12.0), color);
    r.right() - left_center.x
}

pub fn event_color(t: &str) -> Color32 {
    match t {
        "person" => PERSON,
        "vehicle" => VEHICLE,
        "pet" => PET,
        _ => MOTION,
    }
}

/// The event icons' tint (motion a little lighter than its timeline colour).
pub fn event_tint(t: &str) -> Color32 { if t == "person" || t == "vehicle" || t == "pet" { event_color(t) } else { Color32::from_rgb(0xA9, 0xB1, 0xC0) } }

/// The app mark: a rounded square filled with the diagonal blue gradient (light top left, deep bottom right, as the
/// web and Android marks), with the home icon. One mesh for the whole shape, so the gradient follows the rounded
/// corners, and a feathered rim one pixel wide for a smooth edge.
pub fn brand_mark(ui: &Ui, rect: Rect) {
    let light = Color32::from_rgb(0x5B, 0x9B, 0xFF);
    let deep = Color32::from_rgb(0x3A, 0x6F, 0xE0);
    let lerp = |t: f32| {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color32::from_rgb(m(light.r(), deep.r()), m(light.g(), deep.g()), m(light.b(), deep.b()))
    };
    let shade = |p: Pos2| lerp((((p.x - rect.left()) / rect.width() + (p.y - rect.top()) / rect.height()) * 0.5).clamp(0.0, 1.0));
    let rad = rect.width().min(rect.height()) * 0.28;
    let half_aa = 0.5 / ui.ctx().pixels_per_point();
    // The outline: a quarter circle per corner (clockwise from the bottom right), each point with its outward normal.
    const N: usize = 12;
    let mut rim: Vec<(Pos2, Vec2)> = Vec::with_capacity(4 * (N + 1));
    for (c, a0) in [(rect.right_bottom() + Vec2::new(-rad, -rad), 0.0f32), (rect.left_bottom() + Vec2::new(rad, -rad), 90.0), (rect.left_top() + Vec2::new(rad, rad), 180.0), (rect.right_top() + Vec2::new(-rad, rad), 270.0)] {
        for i in 0..=N {
            let a = (a0 + 90.0 * i as f32 / N as f32).to_radians();
            let n = Vec2::new(a.cos(), a.sin());
            rim.push((c + n * rad, n));
        }
    }
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), shade(rect.center()));
    for &(p, n) in &rim {
        let inner = p - n * half_aa;
        mesh.colored_vertex(inner, shade(inner));
        mesh.colored_vertex(p + n * half_aa, Color32::TRANSPARENT);
    }
    let k = rim.len() as u32;
    for i in 0..k {
        let j = (i + 1) % k;
        let (a, ao, b, bo) = (1 + 2 * i, 2 + 2 * i, 1 + 2 * j, 2 + 2 * j);
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, ao, b);
        mesh.add_triangle(b, ao, bo);
    }
    ui.painter().add(mesh);
    icons::paint_at(ui.painter(), Icon::Home, rect.center(), rect.width() * 0.58, Color32::WHITE);
}

/// "eufyX" with the X in the accent colour; returns its width.
pub fn wordmark(ui: &Ui, left_center: Pos2, size: f32) -> f32 {
    let r = text(ui, left_center, Align2::LEFT_CENTER, "eufy", bold(size), TEXT);
    let r2 = text(ui, Pos2::new(r.right(), left_center.y), Align2::LEFT_CENTER, "X", bold(size), ACCENT);
    r2.right() - left_center.x
}

/// A vertical gradient band (shades over pictures).
pub fn vgradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(mesh);
}

/// A sparkline of a ring buffer (`count` samples taken, newest at the right), scaled to its own peak.
pub fn sparkline(ui: &Ui, rect: Rect, data: &[f32], count: usize, color: Color32) {
    ui.painter().rect_filled(rect, 6, white(0x10));
    let n = data.len();
    let shown = count.min(n);
    if shown < 2 {
        return;
    }
    let mut peak = 0f32;
    for k in 0..shown {
        peak = peak.max(data[(count - shown + k) % n]);
    }
    if peak <= 0.0 {
        peak = 1.0;
    }
    let dx = rect.width() / (n - 1) as f32;
    let pts: Vec<Pos2> = (0..shown)
        .map(|k| {
            let v = data[(count - shown + k) % n];
            Pos2::new(rect.right() - (shown - 1 - k) as f32 * dx, rect.bottom() - (v / peak) * (rect.height() - 3.0))
        })
        .collect();
    // Fill under the line, column by column (convex quads).
    for w in pts.windows(2) {
        let q = vec![w[0], w[1], Pos2::new(w[1].x, rect.bottom()), Pos2::new(w[0].x, rect.bottom())];
        ui.painter().add(egui::Shape::convex_polygon(q, alpha(color, 0.16), Stroke::NONE));
    }
    ui.painter().add(egui::Shape::line(pts, Stroke::new(1.5, color)));
}

/// A floating panel (menus, pickers) at `pos` (its `pivot` corner), on top of everything. Returns the body's result
/// and whether it should close (a click outside it, or Esc). `opened_pass`: the frame it was opened on (that
/// frame's click doesn't close it).
pub fn popup<R>(ui: &Ui, id: Id, pos: Pos2, pivot: Align2, width: f32, opened_pass: u64, body: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let ctx = ui.ctx().clone();
    let resp = egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(pos).pivot(pivot).constrain(true).show(&ctx, |ui| {
        egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(12, 10))
            .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 24, spread: 0, color: black(0x80) })
            .show(ui, |ui| {
                ui.set_width(width);
                body(ui)
            })
            .inner
    });
    let rect = resp.response.rect;
    let pass = ctx.cumulative_pass_nr();
    let outside = pass > opened_pass
        && ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().map(|p| !rect.contains(p)).unwrap_or(false));
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
    (resp.inner, outside || esc)
}

/// A menu item row inside [`popup`]; returns clicked.
pub fn menu_item(ui: &mut Ui, label: &str, selected: bool, id: Id) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    let resp = click(ui, r, id);
    if resp.hovered() || selected {
        ui.painter().rect_filled(r, 8, if selected { alpha(ACCENT, 0.16) } else { white(0x0C) });
    }
    text_clipped(ui, Pos2::new(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, label, if selected { bold(14.0) } else { font(14.0) }, TEXT, r.width() - 20.0);
    resp.clicked()
}
