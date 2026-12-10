//! A camera's page (Android's CameraScreen.kt): the picture, its state, how it's connected, hardware and firmware,
//! every reading the cloud reports, renaming it, and its settings, activity zones row, notification snooze and (S4) Wi-Fi
//! signal test ([`crate::settings_device`]). Changes are only ever made on the user's click.

use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use eufy_core::{CameraState, Device, PropValue, StationDetails};

use crate::app::Nav;
use crate::homebase::{all_info, fact, fact_rows, model_label, model_name, page_column, push, Fact, Picker};
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::rt::{self, Tx};
use crate::theme::*;
use crate::util::date_text;
use crate::widgets::*;

const WIRED: [&str; 2] = ["T8172", "T8600"];

struct CamFacts {
    model: Option<String>,
    model_name: Option<String>,
    firmware: Option<String>,
    wired: bool,
    status: Vec<Fact>,
    network: Vec<Fact>,
    readings: Vec<Fact>,
    hardware: Vec<Fact>,
    raw_params: Vec<Fact>,
    raw_record: Vec<Fact>,
}

fn prop_label(k: &str) -> String {
    let mut s = String::new();
    let mut prev_lower = false;
    for c in k.chars() {
        if c.is_uppercase() && prev_lower {
            s.push(' ');
        }
        prev_lower = c.is_lowercase();
        s.push(c.to_ascii_lowercase());
    }
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn prop_text(v: &PropValue) -> String {
    match v {
        PropValue::Bool(true) => "On".into(),
        PropValue::Bool(false) => "Off".into(),
        PropValue::Float(f) if f.fract() == 0.0 => format!("{}", *f as i64),
        PropValue::Float(f) => f.to_string(),
        PropValue::Int(i) => i.to_string(),
        PropValue::Str(s) => s.clone(),
        PropValue::Null => "—".into(),
    }
}

impl CamFacts {
    fn of(sn: &str, device: Option<&Device>, d: Option<&StationDetails>) -> CamFacts {
        let mut k = Picker::new(d);
        k.r(&["device_name", "device_sn"]);
        let model = k.r(&["device_model"]).or_else(|| device.map(|d| d.model.clone()).filter(|m| !m.is_empty()));
        let firmware = k.r(&["main_sw_version"]);
        let wired = model.as_deref().map(|m| WIRED.iter().any(|w| m.to_uppercase().starts_with(w))).unwrap_or(false);
        let mut status = vec![];
        push(&mut status, "State", device.map(|d| match d.state() { CameraState::On => "On", CameraState::Off => "Switched off", CameraState::Offline => "Offline (not connected to the HomeBase)" }.to_string()));
        push(&mut status, "Power", if wired { Some("Wired".into()) } else { device.and_then(|d| d.battery()).map(|b| format!("Battery, {b}%")) });
        push(&mut status, "Signal", device.and_then(|d| d.wifi_rssi()).filter(|r| *r > -100).map(|r| format!("{r} dBm ({})", if r >= -50 { "excellent" } else if r >= -60 { "good" } else if r >= -70 { "fair" } else { "weak" })));
        push(&mut status, "Firmware update", crate::homebase::update_text(&[k.r(&["needUpdate", "need_update"]), k.p(1134)]));
        push(&mut status, "Added to the account", k.r(&["create_time"]).filter(|v| v.parse::<i64>().map(|n| n > 0).unwrap_or(true)).map(|v| date_text(&v)));
        push(&mut status, "Cloud record updated", k.r(&["update_time"]).filter(|v| v.parse::<i64>().map(|n| n > 0).unwrap_or(true)).map(|v| date_text(&v)));
        let mut network = vec![];
        let ip = d.and_then(|d| d.lan_ip.clone()).or_else(|| k.r(&["ip_addr", "local_ip"]));
        push(&mut network, "IP address", ip);
        push(&mut network, "Wi-Fi network", k.r(&["wifi_ssid"]));
        push(&mut network, "Wi-Fi MAC", k.r(&["wifi_mac"]));
        push(&mut network, "Bluetooth MAC", k.r(&["bt_mac"]));
        let readings = device
            .map(|d| d.props.iter().filter(|(k, v)| !["battery", "wifiRssi", "enabled"].contains(&k.as_str()) && **v != PropValue::Null).map(|(k, v)| fact(&prop_label(k), prop_text(v))).collect())
            .unwrap_or_default();
        let mut hardware = vec![];
        let mn = model_name(model.as_deref());
        push(&mut hardware, "Model", model_label(model.as_deref()));
        push(&mut hardware, "Serial number", Some(d.map(|d| d.sn.clone()).unwrap_or_else(|| sn.to_string())));
        push(&mut hardware, "Firmware", firmware.clone());
        push(&mut hardware, "Firmware released", k.r(&["main_sw_time"]).map(|v| date_text(&v)));
        push(&mut hardware, "Secondary firmware", k.r(&["sec_sw_version"]));
        push(&mut hardware, "Secondary firmware released", k.r(&["sec_sw_time"]).map(|v| date_text(&v)));
        push(&mut hardware, "Hardware version", k.r(&["main_hw_version"]));
        push(&mut hardware, "Secondary hardware", k.r(&["sec_hw_version"]));
        push(&mut hardware, "Device type", k.r(&["device_type"]));
        push(&mut hardware, "SKU", k.r(&["sku_number"]));
        push(&mut hardware, "Lot", k.r(&["lot_number"]));
        push(&mut hardware, "Cloud device id", k.r(&["device_id"]));
        push(&mut hardware, "HomeBase", k.r(&["station_sn"]));
        let (raw_params, raw_record) = k.rest();
        CamFacts { model, model_name: mn, firmware, wired, status, network, readings, hardware, raw_params, raw_record }
    }
}

pub struct CameraUi {
    sn: String,
    tx: Tx<Result<Option<StationDetails>, String>>,
    rx: std::sync::mpsc::Receiver<Result<Option<StationDetails>, String>>,
    details: Option<StationDetails>,
    error: Option<String>,
    route: Option<String>,
    route_at: Instant,
    all_open: bool,
    rename: Option<(String, bool, Option<String>, u64)>,
    escape_used: bool,
    settings: crate::settings_device::DeviceSettingsUi,
}

impl CameraUi {
    pub fn new(m: &Model, sn: &str) -> CameraUi {
        let (tx, rx) = rt::channel(&m.ctx);
        let settings = crate::settings_device::DeviceSettingsUi::new(m, sn);
        let mut c = CameraUi { sn: sn.into(), tx, rx, details: None, error: None, route: None, route_at: Instant::now(), all_open: false, rename: None, escape_used: false, settings };
        c.load(m, false);
        c
    }

    pub fn consumed_escape(&self) -> bool { self.escape_used }

    /// Back from the zone editor: its row reads the zones again (a save there changed the held table).
    pub fn zones_closed(&mut self) { self.settings.reload_zones(); }

    fn load(&mut self, m: &Model, fresh: bool) {
        let (b, tx, sn) = (m.backend.clone(), self.tx.clone(), self.sn.clone());
        rt::spawn(async move {
            if fresh {
                let _ = b.devices(true).await;
            }
            tx.send(b.device_details(&sn).await.map_err(|e| e.to_string()));
        });
    }

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model, f5: bool) -> Option<Nav> {
        self.escape_used = false;
        while let Ok(r) = self.rx.try_recv() {
            match r {
                Ok(d) => {
                    self.error = d.is_none().then(|| "Not available".into());
                    self.details = d;
                }
                Err(e) => self.error = Some(e),
            }
        }
        if Instant::now() >= self.route_at {
            self.route_at = Instant::now() + Duration::from_secs(2);
            self.route = m.backend.route(&self.sn);
        }
        ui.ctx().request_repaint_after(self.route_at.saturating_duration_since(Instant::now()));
        let device = m.device(&self.sn).cloned();
        let station = device.as_ref().and_then(|d| d.station_sn.clone()).and_then(|st| m.home.others.iter().find(|o| o.sn == st).cloned());
        let f = CamFacts::of(&self.sn, device.as_ref(), self.details.as_ref());
        let name = device.as_ref().map(|d| d.name.clone()).or_else(|| self.details.as_ref().and_then(|d| d.record.get("device_name").cloned())).unwrap_or_else(|| "Camera".into());
        let (back, refresh) = page_header(ui, "Camera", true, true);
        if refresh || f5 {
            self.load(m, true);
            self.settings.load(true);
        }
        let mut nav = back.then_some(Nav::Back);
        let mut open_rename = false;
        page_column(ui, "cam-scroll", |ui| {
            if let Some(n) = self.header(ui, m, device.as_ref(), &name, &f, &mut open_rename) {
                nav = Some(n);
            }
            if let Some(e) = &self.error {
                ui.add_space(12.0);
                para(ui, &format!("Couldn't load the cloud details: {e}"), 13.0, BAD);
            }
            if !f.status.is_empty() {
                section_icon(ui, Some(Icon::Pulse), "Status", |ui| fact_rows(ui, &f.status, true, None));
            }
            section_icon(ui, Some(Icon::Link), "Connection", |ui| {
                let mut v = vec![fact("Reached", match self.route.as_deref() { Some("local") => "On your home network", Some("remote") => "Over the internet", Some("relay") => "Through a eufy relay", _ => "Not connected right now" })];
                if let Some(c) = device.as_ref().and_then(|d| d.channel) {
                    v.push(fact("Channel on the HomeBase", c.to_string()));
                }
                v.extend(f.network.iter().map(|x| fact(&x.label, x.value.clone())));
                fact_rows(ui, &v, true, self.route.as_deref());
                if let Some(st) = &station {
                    row_divider(ui);
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
                    let resp = click(ui, r, Id::unique("cam-hb"));
                    if resp.hovered() {
                        ui.painter().rect_filled(r.shrink(1.0), 14, white(0x08));
                    }
                    if !crate::device_pics::paint(ui, &st.model, Rect::from_center_size(Pos2::new(r.left() + 23.0, r.center().y), Vec2::splat(28.0))) {
                        icons::paint_at(ui.painter(), Icon::Base, Pos2::new(r.left() + 23.0, r.center().y), 18.0, MUTED);
                    }
                    text(ui, Pos2::new(r.left() + 42.0, r.center().y - 9.0), Align2::LEFT_CENTER, &st.name, font(14.5), TEXT);
                    text(ui, Pos2::new(r.left() + 42.0, r.center().y + 10.0), Align2::LEFT_CENTER, "The HomeBase it records to", font(12.5), MUTED);
                    icons::paint_at(ui.painter(), Icon::Right, Pos2::new(r.right() - 22.0, r.center().y), 18.0, MUTED);
                    if resp.clicked() {
                        nav = Some(Nav::HomeBase(st.sn.clone()));
                    }
                }
            });
            // Detection (+ activity zones) · Recording · Indicators · Notifications (+ snooze) and the S4's signal test:
            // changeable.
            if self.settings.show(ui, m) {
                nav = Some(Nav::Zones(self.sn.clone()));
            }
            if !f.hardware.is_empty() {
                section_icon(ui, Some(Icon::Chip), "Hardware and firmware", |ui| fact_rows(ui, &f.hardware, true, None));
            }
            if !f.readings.is_empty() {
                section_icon(ui, Some(Icon::Stats), "Readings and settings", |ui| fact_rows(ui, &f.readings, true, None));
            }
            section_icon(ui, Some(Icon::List), "All info", |ui| all_info(ui, &mut self.all_open, &f.raw_params, &f.raw_record, vec![]));
            ui.add_space(14.0);
            para(ui, "The name and the settings above can be changed here; the rest shows what the camera, the HomeBase and the eufy cloud report.", 12.0, MUTED);
        });
        if open_rename && device.is_some() {
            self.rename = Some((name.clone(), false, None, ui.ctx().cumulative_pass_nr()));
            m.rename_result = None;
        }
        self.rename_dialog(ui, m, &name);
        nav
    }

    fn header(&self, ui: &mut Ui, m: &Model, device: Option<&Device>, name: &str, f: &CamFacts, rename: &mut bool) -> Option<Nav> {
        let mut nav = None;
        let state = device.map(|d| d.state());
        card(ui, |ui| {
            let w = ui.available_width();
            let (pic, _) = ui.allocate_exact_size(Vec2::new(w, w * 9.0 / 16.0), Sense::hover());
            let top = egui::CornerRadius { nw: 16, ne: 16, sw: 0, se: 0 };
            ui.painter().rect_filled(pic, top, Color32::from_rgb(0x0A, 0x0B, 0x0E));
            if let Some(cp) = m.home.pictures.get(&self.sn) {
                crate::home::paint_cover(ui, &cp.tex, pic, Color32::WHITE, top);
                if state != Some(CameraState::On) {
                    ui.painter().rect_filled(pic, top, Color32::from_rgba_unmultiplied(0x0C, 0x0E, 0x12, 0x73));
                }
            }
            vgradient(ui, Rect::from_min_max(Pos2::new(pic.left(), pic.bottom() - 70.0), pic.max), Color32::TRANSPARENT, black(0xB3));
            let mut x = pic.left() + 12.0;
            let mut chip = |ui: &Ui, icon: Icon, label: &str, primary: bool, tab: &str| {
                let tw = text_width(ui, label, bold(13.0));
                let r = Rect::from_min_size(Pos2::new(x, pic.bottom() - 44.0), Vec2::new(tw + 44.0, 32.0));
                let resp = click(ui, r, Id::unique(("cam-act", tab)));
                let fg = if primary { Color32::from_rgb(0x11, 0x11, 0x11) } else { Color32::WHITE };
                ui.painter().rect_filled(r, 16, if primary { if resp.hovered() { Color32::from_gray(225) } else { Color32::WHITE } } else if resp.hovered() { white(0x60) } else { white(0x40) });
                icons::paint_at(ui.painter(), icon, Pos2::new(r.left() + 19.5, r.center().y), 15.0, fg);
                text(ui, Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, label, bold(13.0), fg);
                x = r.right() + 8.0;
                resp.clicked()
            };
            if state == Some(CameraState::On) && chip(ui, Icon::Live, "Live", true, "live") {
                nav = Some(Nav::Player { sn: self.sn.clone(), tab: "live", event: None });
            }
            if state != Some(CameraState::On) && chip(ui, Icon::History, "Playback", false, "playback") {
                nav = Some(Nav::Player { sn: self.sn.clone(), tab: "playback", event: None });
            }
            if chip(ui, Icon::Bell, "Events", false, "events") {
                nav = Some(Nav::Events { sn: self.sn.clone(), day: crate::util::today() });
            }
            // eufy's picture of the camera (when there's one for its model) to the left of the name and facts.
            let pic_model = f.model.clone().or_else(|| device.map(|d| d.model.clone())).unwrap_or_default();
            let with_pic = crate::device_pics::has(&pic_model);
            let info = egui::Frame::new().inner_margin(egui::Margin { left: if with_pic { 104 } else { 16 }, right: 8, top: 12, bottom: 14 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
                let dot = match state { Some(CameraState::On) => OK, Some(CameraState::Offline) => BAD, _ => Color32::from_rgb(0x59, 0x60, 0x6E) };
                ui.painter().circle_filled(Pos2::new(r.left() + 4.0, r.center().y), 4.0, dot);
                let nr = text_clipped(ui, Pos2::new(r.left() + 17.0, r.center().y), Align2::LEFT_CENTER, name, bold(21.0), TEXT, r.width() - 70.0);
                if icon_button(ui, Pos2::new(nr.right() + 22.0, r.center().y), 36.0, Icon::Edit, 19.0, MUTED, Id::unique("cam-rename"), device.is_some()).on_hover_text("Rename").clicked() {
                    *rename = true;
                }
                let sub = [model_label(f.model.as_deref()), state.map(|s| match s { CameraState::On => "On", CameraState::Off => "Switched off", CameraState::Offline => "Offline" }.to_string())].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                let (sr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
                text(ui, Pos2::new(sr.left() + 17.0, sr.center().y), Align2::LEFT_CENTER, sub, font(13.5), MUTED);
                ui.add_space(8.0);
                let (ir, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
                let mut x = ir.left() + 17.0;
                let cy = ir.center().y;
                if state == Some(CameraState::Offline) {
                    wifi_bars(ui, Rect::from_center_size(Pos2::new(x + 7.5, cy), Vec2::splat(15.0)), None);
                    x = text(ui, Pos2::new(x + 20.0, cy), Align2::LEFT_CENTER, "No signal", font(13.0), MUTED).right() + 14.0;
                } else if let Some(r) = device.and_then(|d| d.wifi_rssi()).filter(|v| *v > -100) {
                    wifi_bars(ui, Rect::from_center_size(Pos2::new(x + 7.5, cy), Vec2::splat(15.0)), Some(r));
                    x = text(ui, Pos2::new(x + 20.0, cy), Align2::LEFT_CENTER, format!("{r} dBm"), font(13.0), MUTED).right() + 14.0;
                }
                if f.wired {
                    icons::paint_at(ui.painter(), Icon::Plug, Pos2::new(x + 7.5, cy), 15.0, MUTED);
                    x = text(ui, Pos2::new(x + 19.0, cy), Align2::LEFT_CENTER, "Wired power", font(13.0), MUTED).right() + 14.0;
                } else if let Some(b) = device.and_then(|d| d.battery()) {
                    x += battery(ui, Pos2::new(x, cy), b) + 14.0;
                }
                if let Some(fw) = &f.firmware {
                    text(ui, Pos2::new(x, cy), Align2::LEFT_CENTER, format!("Firmware {fw}"), font(13.0), MUTED);
                }
            });
            if with_pic {
                let ir = info.response.rect;
                crate::device_pics::paint(ui, &pic_model, Rect::from_center_size(Pos2::new(ir.left() + 56.0, ir.center().y), Vec2::splat(84.0)));
            }
        });
        nav
    }

    /// Rename (only on the user's request): Save sends it to the HomeBase, which passes it on to eufy's cloud.
    fn rename_dialog(&mut self, ui: &mut Ui, m: &mut Model, current: &str) {
        let Some((mut text_v, mut busy, mut error, opened)) = self.rename.take() else { return };
        if busy {
            if let Some((sn, err)) = m.rename_result.take() {
                if sn == self.sn {
                    busy = false;
                    match err {
                        None => return,
                        Some(e) => error = Some(format!("Couldn't rename it: {e}")),
                    }
                }
            }
        }
        let screen = ui.ctx().content_rect();
        ui.painter().clone().with_layer_id(egui::LayerId::new(egui::Order::Middle, Id::unique("dim"))).rect_filled(screen, 0, black(0x99));
        let clean = text_v.trim().to_string();
        let ok = !clean.is_empty() && clean != current && clean.len() <= 127;
        let mut save = false;
        let mut cancel = false;
        let (_, close) = popup(ui, Id::unique("rename-dlg"), screen.center(), Align2::CENTER_CENTER, 340.0, opened, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.add(egui::Label::new(egui::RichText::new("Rename camera").font(bold(18.0)).color(TEXT)));
            let te = ui.add_enabled(!busy, egui::TextEdit::singleline(&mut text_v).char_limit(64).hint_text("Name").desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8)));
            if ui.ctx().cumulative_pass_nr() <= opened + 1 {
                te.request_focus();
            }
            if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                save = true;
            }
            para(ui, error.as_deref().unwrap_or("The HomeBase passes the new name on to the eufy app too."), 12.5, if error.is_some() { BAD } else { MUTED });
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(80.0, 34.0), Sense::hover());
                    let resp = click_enabled(ui, r, Id::unique("rn-save"), ok && !busy);
                    ui.painter().rect_filled(r, 10, if ok && !busy && resp.hovered() { alpha(ACCENT, 0.2) } else { Color32::TRANSPARENT });
                    if busy {
                        spinner(ui, r.center(), 7.0, ACCENT, 2.0);
                    } else {
                        text(ui, r.center(), Align2::CENTER_CENTER, "Save", bold(14.0), if ok { ACCENT } else { MUTED });
                    }
                    save |= resp.clicked();
                    let (r, _) = ui.allocate_exact_size(Vec2::new(80.0, 34.0), Sense::hover());
                    let resp = click_enabled(ui, r, Id::unique("rn-cancel"), !busy);
                    ui.painter().rect_filled(r, 10, hover_tint(&resp));
                    text(ui, r.center(), Align2::CENTER_CENTER, "Cancel", bold(14.0), MUTED);
                    cancel = resp.clicked();
                });
            });
        });
        if save && ok && !busy {
            busy = true;
            error = None;
            m.rename(&self.sn, &clean);
        }
        if (cancel || close) && !busy {
            self.escape_used = true;
            return;
        }
        let _ = (Stroke::NONE, StrokeKind::Inside);
        self.rename = Some((text_v, busy, error, opened));
    }
}
