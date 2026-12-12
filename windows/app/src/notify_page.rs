//! Settings → Notifications (Android's ui/NotificationSettings.kt): on / off with the connection's state, a test
//! notification, text only or with the event's picture, what to notify about, which cameras. Also the Settings
//! tab's Notifications and Windows sections.

use egui::{Align2, Id, Pos2, Rect, Sense, Ui, Vec2};
use eufy_core::push::PushState;

use crate::app::Nav;
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::notify::{Alerts, KINDS};
use crate::settings_page::toggle_row;
use crate::theme::*;
use crate::widgets::*;

fn kind_icon(k: &str) -> Icon {
    match k {
        "person" => Icon::Person,
        "ring" => Icon::Doorbell,
        "vehicle" => Icon::Vehicle,
        "pet" => Icon::Pet,
        "package" => Icon::Package,
        "sound" => Icon::Sound,
        _ => Icon::Motion,
    }
}

/// The status line under "Event notifications".
fn status(enabled: bool, st: &PushState) -> String {
    if !enabled {
        return "Get an alert when your cameras see something.".into();
    }
    match st {
        PushState::On => "On.".into(),
        PushState::Failed(e) => format!("Couldn't turn alerts on ({e}). Trying again."),
        PushState::Connecting => "On: connecting…".into(),
        PushState::Off => "On: setting up…".into(),
    }
}

/// A row that does something (or opens a page): icon, title, a line under it, a chevron when it opens a page.
fn action_row(ui: &mut Ui, icon: Icon, title: &str, sub: &str, chevron: bool, id: Id) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 62.0), Sense::hover());
    let resp = click(ui, r, id);
    if resp.hovered() {
        ui.painter().rect_filled(r.shrink(1.0), 14, white(0x08));
    }
    icons::paint_at(ui.painter(), icon, Pos2::new(r.left() + 23.0, r.center().y), 18.0, MUTED);
    text(ui, Pos2::new(r.left() + 42.0, r.center().y - 9.0), Align2::LEFT_CENTER, title, bold(15.0), TEXT);
    text_clipped(ui, Pos2::new(r.left() + 42.0, r.center().y + 10.0), Align2::LEFT_CENTER, sub, font(12.5), MUTED, r.width() - 90.0);
    if chevron {
        icons::paint_at(ui.painter(), Icon::Right, Pos2::new(r.right() - 24.0, r.center().y), 18.0, MUTED);
    }
    resp.clicked()
}

/// Text only or with the event's picture: the choice when it changed (true: with picture).
fn style_row(ui: &mut Ui, picture: bool) -> Option<bool> {
    const OPTIONS: [(&str, &str); 2] = [("text", "Text only"), ("picture", "With picture")];
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 62.0), Sense::hover());
    icons::paint_at(ui.painter(), Icon::Camera, Pos2::new(r.left() + 23.0, r.center().y), 18.0, if picture { ACCENT } else { MUTED });
    text(ui, Pos2::new(r.left() + 42.0, r.center().y - 9.0), Align2::LEFT_CENTER, "Show", bold(15.0), TEXT);
    let sub = if picture { "What happened and the event's picture." } else { "What happened, in words." };
    text_clipped(ui, Pos2::new(r.left() + 42.0, r.center().y + 10.0), Align2::LEFT_CENTER, sub, font(12.5), MUTED, r.width() - 260.0);
    let w = OPTIONS.iter().map(|(_, l)| text_width(ui, l, bold(12.0)) + 20.0).sum::<f32>() + 4.0;
    let sr = Rect::from_min_size(Pos2::new(r.right() - 14.0 - w, r.center().y - 14.0), Vec2::new(w, 28.0));
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(sr));
    segmented(&mut c, &OPTIONS, if picture { "picture" } else { "text" }, Id::unique("notify-style")).map(|v| v == "picture")
}

/// The Settings tab's Notifications and Windows sections.
pub fn settings_sections(c: &mut Ui, m: &mut Model, alerts: &Alerts) -> Option<Nav> {
    let mut nav = None;
    section_icon(c, Some(Icon::Bell), "Notifications", |ui| {
        let sub = status(m.settings.notify_enabled(), &alerts.state());
        if action_row(ui, Icon::Bell, "Event notifications", &sub, true, Id::unique("set-notify")) {
            nav = Some(Nav::Notifications);
        }
    });
    let mac = cfg!(target_os = "macos");
    section_icon(c, Some(Icon::Panel), if mac { "macOS" } else { "Windows" }, |ui| {
        let tray = m.settings.tray_on_close();
        let (title, sub) = if mac {
            ("Keep running in the menu bar when closed", "Closing the window leaves eufyX in the menu bar, so notifications keep coming.")
        } else {
            ("Keep running in the tray when closed", "Closing the window leaves eufyX in the notification area, so notifications keep coming.")
        };
        if toggle_row(ui, Icon::Collapse, title, sub, tray, Id::unique("set-tray")) {
            m.settings.set_tray_on_close(!tray);
        }
        row_divider(ui);
        let auto = m.settings.start_with_windows();
        let (title, sub) = if mac {
            ("Open at login (in the menu bar)", "Log in to your Mac and eufyX starts, hidden in the menu bar.")
        } else {
            ("Start with Windows (in the tray)", "Sign in to Windows and eufyX starts, hidden in the notification area.")
        };
        if toggle_row(ui, Icon::Power, title, sub, auto, Id::unique("set-autostart")) {
            m.settings.set_start_with_windows(!auto);
            crate::tray::set_autostart(!auto);
        }
    });
    nav
}

/// The Notifications page.
pub fn show(ui: &mut Ui, m: &mut Model, alerts: &Alerts) -> Option<Nav> {
    let mut nav = None;
    let full = ui.available_width();
    let col = full.min(720.0);
    let x0 = ui.max_rect().left() + (full - col) / 2.0;
    let hdr = Rect::from_min_size(Pos2::new(x0, ui.cursor().top()), Vec2::new(col, 56.0));
    let mut h = ui.new_child(egui::UiBuilder::new().max_rect(hdr));
    if page_header(&mut h, "Notifications", true, false).0 {
        nav = Some(Nav::Back);
    }
    ui.allocate_space(Vec2::new(full, 56.0));
    let msg_id = Id::unique("notify-test-msg");
    egui::ScrollArea::vertical().id_salt("notify-scroll").auto_shrink(false).show(ui, |ui| {
        let r = Rect::from_min_size(Pos2::new(x0 + 16.0, ui.cursor().top()), Vec2::new(col - 32.0, 10_000.0));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.spacing_mut().item_spacing.y = 0.0;
        let enabled = m.settings.notify_enabled();
        section_icon(&mut c, Some(Icon::Bell), "Notifications", |ui| {
            if toggle_row(ui, Icon::Bell, "Event notifications", &status(enabled, &alerts.state()), enabled, Id::unique("notify-on")) {
                m.settings.set_notify_enabled(!enabled);
            }
            row_divider(ui);
            let msg: Option<String> = ui.ctx().data(|d| d.get_temp(msg_id));
            let sub = msg.unwrap_or_else(|| if cfg!(target_os = "macos") { "Shows what an event looks like. macOS's own settings decide whether it pops up." } else { "Shows what an event looks like. Windows' own settings decide whether it pops up." }.into());
            if action_row(ui, Icon::Bell, "Send a test notification", &sub, false, Id::unique("notify-test")) {
                let cam = m.home.cameras.first().map(|d| (d.sn.clone(), d.name.clone()));
                let pic = cam.as_ref().filter(|_| m.settings.notify_picture()).and_then(|(sn, _)| m.cache.picture(sn)).map(|p| p.0);
                let res = alerts.test(cam.as_ref().map(|(sn, name)| (sn.as_str(), name.as_str())), pic);
                let text = match res {
                    Ok(()) => "Sent. Click it to open that camera's latest recording.".to_string(),
                    Err(e) => format!("Couldn't show it: {e}"),
                };
                ui.ctx().data_mut(|d| d.insert_temp(msg_id, text));
            }
        });
        if enabled {
            section_icon(&mut c, Some(Icon::Camera), "Notification style", |ui| {
                let pic = m.settings.notify_picture();
                if let Some(v) = style_row(ui, pic) {
                    m.settings.set_notify_picture(v);
                    alerts.apply_filter(&m.settings);
                }
            });
            section_icon(&mut c, Some(Icon::Filter), "Notify me about", |ui| {
                let off = m.settings.notify_off_kinds();
                for (i, (key, label)) in KINDS.iter().enumerate() {
                    if i > 0 {
                        row_divider(ui);
                    }
                    let on = !off.iter().any(|k| k == key);
                    if toggle_row(ui, kind_icon(key), label, if on { "Notify" } else { "Don't notify" }, on, Id::unique(("notify-kind", *key))) {
                        let mut v: Vec<String> = off.iter().filter(|k| *k != key).cloned().collect();
                        if on {
                            v.push(key.to_string());
                        }
                        m.settings.set_notify_off_kinds(&v);
                        alerts.apply_filter(&m.settings);
                    }
                }
            });
            if !m.home.cameras.is_empty() {
                section_icon(&mut c, Some(Icon::Cams), "Cameras", |ui| {
                    let muted = m.settings.notify_muted();
                    let cams: Vec<(String, String)> = m.home.cameras.iter().map(|d| (d.sn.clone(), d.name.clone())).collect();
                    for (i, (sn, name)) in cams.iter().enumerate() {
                        if i > 0 {
                            row_divider(ui);
                        }
                        let on = !muted.contains(sn);
                        if toggle_row(ui, Icon::Cams, name, if on { "Notify" } else { "Don't notify" }, on, Id::unique(("notify-cam", sn.as_str()))) {
                            let mut v: Vec<String> = muted.iter().filter(|s| *s != sn).cloned().collect();
                            if on {
                                v.push(sn.clone());
                            }
                            m.settings.set_notify_muted(&v);
                            alerts.apply_filter(&m.settings);
                        }
                    }
                });
            }
        }
        c.add_space(24.0);
        let h = c.min_rect().height();
        ui.allocate_space(Vec2::new(full, h));
    });
    nav
}
