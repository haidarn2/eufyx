//! The Settings tab (Android's SettingsScreen.kt): grouped cards in a centred column.

use egui::{Align2, Id, Pos2, Rect, Sense, Ui, Vec2};

use crate::icons::{self, Icon};
use crate::model::Model;
use crate::theme::*;
use crate::widgets::*;

pub fn toggle_row(ui: &mut Ui, icon: Icon, title: &str, sub: &str, on: bool, id: Id) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 62.0), Sense::hover());
    let resp = click(ui, r, id);
    if resp.hovered() {
        ui.painter().rect_filled(r.shrink(1.0), 14, white(0x08));
    }
    icons::paint_at(ui.painter(), icon, Pos2::new(r.left() + 23.0, r.center().y), 18.0, if on { ACCENT } else { MUTED });
    text(ui, Pos2::new(r.left() + 42.0, r.center().y - 9.0), Align2::LEFT_CENTER, title, bold(15.0), TEXT);
    text_clipped(ui, Pos2::new(r.left() + 42.0, r.center().y + 10.0), Align2::LEFT_CENTER, sub, font(12.5), MUTED, r.width() - 130.0);
    let sw = Rect::from_center_size(Pos2::new(r.right() - 38.0, r.center().y), Vec2::new(52.0, 32.0));
    let flipped = switch(ui, sw, on, id.with("sw"));
    resp.clicked() || flipped
}

fn key_row(ui: &mut Ui, keys: &str, what: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let tw = text_width(ui, keys, bold(12.0));
    let kr = Rect::from_min_size(Pos2::new(r.left() + 14.0, r.center().y - 11.0), Vec2::new(tw + 14.0, 22.0));
    ui.painter().rect_filled(kr, 6, PANEL2);
    text(ui, kr.center(), Align2::CENTER_CENTER, keys, bold(12.0), TEXT);
    text(ui, Pos2::new(r.left() + 150.0, r.center().y), Align2::LEFT_CENTER, what, font(13.0), MUTED);
}

pub fn show(ui: &mut Ui, m: &mut Model, alerts: &crate::notify::Alerts, updates: &mut crate::updates::Updater) -> Option<crate::app::Nav> {
    let mut nav = None;
    let full = ui.available_width();
    let col = full.min(720.0);
    let x0 = ui.max_rect().left() + (full - col) / 2.0;
    let (hr, _) = ui.allocate_exact_size(Vec2::new(full, 56.0), Sense::hover());
    text(ui, Pos2::new(x0 + 22.0, hr.center().y), Align2::LEFT_CENTER, "Settings", bold(20.0), TEXT);
    egui::ScrollArea::vertical().id_salt("settings-scroll").auto_shrink(false).show(ui, |ui| {
        let r = Rect::from_min_size(Pos2::new(x0 + 16.0, ui.cursor().top()), Vec2::new(col - 32.0, 10_000.0));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.spacing_mut().item_spacing.y = 0.0;
        section_icon(&mut c, Some(Icon::Play), "Live and playback", |ui| {
            let sound = !m.settings.muted();
            if toggle_row(ui, Icon::Sound, "Start with sound", "Play camera audio as soon as a stream starts.", sound, Id::unique("set-sound")) {
                m.settings.set_muted(sound);
            }
        });
        // Notifications and the tray (notify_page.rs).
        nav = crate::notify_page::settings_sections(&mut c, m, alerts);
        section_icon(&mut c, Some(Icon::Person), "Account", |ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 50.0), Sense::hover());
            let resp = click(ui, r, Id::unique("set-signout"));
            if resp.hovered() {
                ui.painter().rect_filled(r.shrink(1.0), 14, alpha(BAD, 0.08));
            }
            icons::paint_at(ui.painter(), Icon::Logout, Pos2::new(r.left() + 23.0, r.center().y), 18.0, BAD);
            text(ui, Pos2::new(r.left() + 42.0, r.center().y), Align2::LEFT_CENTER, "Sign out of eufy", bold(15.0), BAD);
            if resp.clicked() {
                m.sign_out();
            }
        });
        section_icon(&mut c, Some(Icon::Keyboard), "Keyboard", |ui| {
            ui.add_space(6.0);
            key_row(ui, "Space", "Play or pause");
            key_row(ui, "← →", "Back or forward 10 s (playback)");
            key_row(ui, "Shift + ← →", "Previous or next event");
            key_row(ui, "Arrows", "Pan and tilt, while the PTZ pad is open (live)");
            key_row(ui, "M", "Sound on or off");
            key_row(ui, "L", "Go live");
            key_row(ui, "Esc", "Back");
            let mac = cfg!(target_os = "macos");
            key_row(ui, if mac { "⌘R or F5" } else { "F5" }, "Refresh");
            key_row(ui, if mac { "⌃⌘F or F11" } else { "F11" }, "Full screen");
            if mac {
                key_row(ui, "⌘W", "Close the window");
            }
            key_row(ui, if mac { "Scroll, pinch / drag" } else { "Wheel / drag" }, "Zoom and pan the picture");
            ui.add_space(6.0);
        });
        section_icon(&mut c, Some(Icon::Info), "About", |ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 50.0), Sense::hover());
            icons::paint_at(ui.painter(), Icon::Info, Pos2::new(r.left() + 23.0, r.center().y), 18.0, MUTED);
            text(ui, Pos2::new(r.left() + 42.0, r.center().y), Align2::LEFT_CENTER, if cfg!(target_os = "macos") { "eufyX for macOS" } else { "eufyX for Windows" }, font(15.0), TEXT);
            text(ui, Pos2::new(r.right() - 16.0, r.center().y), Align2::RIGHT_CENTER, format!("Version {}", env!("CARGO_PKG_VERSION")), font(13.0), MUTED);
            updates.settings_rows(ui, m);
        });
        c.add_space(24.0);
        let h = c.min_rect().height();
        ui.allocate_space(Vec2::new(full, h));
    });
    nav
}
