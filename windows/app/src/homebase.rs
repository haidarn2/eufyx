//! A HomeBase's page (Android's HomeBaseScreen.kt): everything the app can see about it, read-only: the cloud record
//! and params, its storage (asked over P2P), the live link (polled each second), the devices on it.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use eufy_core::{CameraState, ConnectStage, Device, DeviceKind, LinkStats, SessionInfo, StationDetails, StorageDisk, StorageInfo};

use crate::app::Nav;
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::rt::{self, Tx};
use crate::theme::*;
use crate::util::{self, date_text, plural};
use crate::widgets::*;

pub const LOCAL: Color32 = Color32::from_rgb(0x39, 0xFF, 0x88);
pub const REMOTE: Color32 = Color32::from_rgb(0x3D, 0xC8, 0xFF);

pub struct Fact {
    pub label: String,
    pub value: String,
    pub color: Option<Color32>,
}

pub fn fact(label: &str, value: impl Into<String>) -> Fact { Fact { label: label.into(), value: value.into(), color: None } }

enum HMsg {
    Details(Result<Option<StationDetails>, String>),
    Storage(Result<Option<StorageInfo>, String>),
}

pub struct HomeBaseUi {
    sn: String,
    tx: Tx<HMsg>,
    rx: std::sync::mpsc::Receiver<HMsg>,
    details: Option<StationDetails>,
    details_error: Option<String>,
    storage: Option<StorageInfo>,
    storage_error: Option<String>,
    storage_loading: bool,
    route: Option<String>,
    link: Option<LinkStats>,
    sessions: Vec<SessionInfo>,
    stage: Option<ConnectStage>,
    rtt: [f32; 60],
    samples: usize,
    poll_at: Instant,
    all_open: bool,
}

impl HomeBaseUi {
    pub fn new(m: &Model, sn: &str) -> HomeBaseUi {
        let (tx, rx) = rt::channel(&m.ctx);
        let mut h = HomeBaseUi {
            sn: sn.into(), tx, rx, details: None, details_error: None, storage: None, storage_error: None, storage_loading: true,
            route: None, link: None, sessions: vec![], stage: None, rtt: [0.0; 60], samples: 0, poll_at: Instant::now(), all_open: false,
        };
        h.load(m, false);
        h
    }

    fn load(&mut self, m: &Model, fresh: bool) {
        let (b, tx, sn) = (m.backend.clone(), self.tx.clone(), self.sn.clone());
        self.storage_loading = true;
        rt::spawn(async move {
            if fresh {
                let _ = b.devices(true).await;
            }
            tx.send(HMsg::Details(b.station_details(&sn).await.map_err(|e| e.to_string())));
            tx.send(HMsg::Storage(b.storage_info(&sn, fresh).await.map_err(|e| e.to_string())));
        });
    }

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model, f5: bool) -> Option<Nav> {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                HMsg::Details(r) => match r {
                    Ok(d) => {
                        self.details_error = d.is_none().then(|| "Not available".into());
                        self.details = d;
                    }
                    Err(e) => self.details_error = Some(e),
                },
                HMsg::Storage(r) => {
                    self.storage_loading = false;
                    match r {
                        Ok(s) => {
                            self.storage_error = s.is_none().then(|| "Not available".into());
                            self.storage = s;
                        }
                        Err(e) => self.storage_error = Some(e),
                    }
                }
            }
        }
        // The live link, every second (it only reads what the open sessions already count).
        if Instant::now() >= self.poll_at {
            self.poll_at = Instant::now() + Duration::from_secs(1);
            let b = &m.backend;
            self.route = b.route(&self.sn);
            self.link = b.link_stats(&self.sn);
            self.sessions = b.sessions(&self.sn);
            self.stage = b.connect_stage(&self.sn);
            self.rtt[self.samples % 60] = self.link.as_ref().and_then(|l| l.rtt_ms).unwrap_or(0) as f32;
            self.samples += 1;
        }
        ui.ctx().request_repaint_after(self.poll_at.saturating_duration_since(Instant::now()));
        let device = m.device(&self.sn).cloned();
        let attached: Vec<Device> = m.home.cameras.iter().chain(m.home.others.iter()).filter(|d| d.station_sn.as_deref() == Some(self.sn.as_str()) && d.sn != self.sn).cloned().collect();
        let facts = HbFacts::of(&self.sn, device.as_ref(), self.details.as_ref());
        let (back, refresh) = page_header(ui, "HomeBase", true, true);
        if refresh || f5 {
            self.load(m, true);
        }
        let mut nav = back.then_some(Nav::Back);
        page_column(ui, "hb-scroll", |ui| {
            let name = device.as_ref().map(|d| d.name.clone()).or_else(|| self.details.as_ref().and_then(|d| d.record.get("device_name").cloned())).unwrap_or_else(|| "HomeBase".into());
            self.header(ui, &facts, &name, attached.iter().filter(|d| d.kind == DeviceKind::Camera).count());
            if let Some(e) = &self.details_error {
                ui.add_space(12.0);
                para(ui, &format!("Couldn't load the cloud details: {e}"), 13.0, BAD);
            }
            if !facts.status.is_empty() {
                section_icon(ui, Some(Icon::Pulse), "Status", |ui| fact_rows(ui, &facts.status, false, None));
            }
            section_icon(ui, Some(Icon::Link), "Connection", |ui| self.connection(ui, &attached));
            let mut retry = false;
            section_icon(ui, Some(Icon::Drive), "Storage", |ui| retry = self.storage_card(ui));
            if retry {
                self.storage_error = None;
                self.storage_loading = true;
                let (b, tx, sn) = (m.backend.clone(), self.tx.clone(), self.sn.clone());
                rt::spawn(async move { tx.send(HMsg::Storage(b.storage_info(&sn, true).await.map_err(|e| e.to_string()))) });
            }
            let mut network: Vec<Fact> = facts.network.iter().map(|f| fact(&f.label, f.value.clone())).collect();
            if let Some(s) = self.sessions.iter().find(|s| s.peer.is_some()) {
                network.push(fact("Reached at", format!("{} ({})", s.peer.clone().unwrap(), path_name(s.path.as_deref()))));
            }
            if !network.is_empty() {
                section_icon(ui, Some(Icon::Network), "Network", |ui| fact_rows(ui, &network, false, None));
            }
            if !facts.hardware.is_empty() {
                section_icon(ui, Some(Icon::Chip), "Hardware and firmware", |ui| fact_rows(ui, &facts.hardware, false, None));
            }
            let title = if attached.is_empty() { "Devices on this HomeBase".to_string() } else { format!("Devices on this HomeBase ({})", attached.len()) };
            section_icon(ui, Some(Icon::Cams), &title, |ui| {
                if attached.is_empty() {
                    ui.add_space(14.0);
                    para(ui, "None", 14.0, MUTED);
                    ui.add_space(14.0);
                }
                for (i, d) in attached.iter().enumerate() {
                    if i > 0 {
                        row_divider(ui);
                    }
                    if attached_row(ui, d) {
                        nav = Some(Nav::Player { sn: d.sn.clone(), tab: if d.state() == CameraState::On { "live" } else { "playback" }, event: None });
                    }
                }
            });
            section_icon(ui, Some(Icon::List), "All info", |ui| all_info(ui, &mut self.all_open, &facts.raw_params, &facts.raw_record, self.storage.as_ref().map(|s| s.raw.iter().map(|(k, v)| fact(k, v.clone())).collect()).unwrap_or_default()));
            ui.add_space(14.0);
            para(ui, "Read-only: this page shows what the eufy cloud and the HomeBase report; it changes nothing.", 12.0, MUTED);
        });
        nav
    }

    fn header(&self, ui: &mut Ui, f: &HbFacts, name: &str, cameras: usize) {
        card(ui, |ui| {
            egui::Frame::new().inner_margin(16).show(ui, |ui| {
                ui.set_width(ui.available_width());
                // eufy's picture of the HomeBase when there's one for its model, else the generic icon in a box.
                let model = f.model.as_deref().unwrap_or("");
                let ps = if crate::device_pics::has(model) { 72.0 } else { 52.0 };
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ps), Sense::hover());
                let ib = Rect::from_min_size(r.min, Vec2::splat(ps));
                if !crate::device_pics::paint(ui, model, ib) {
                    ui.painter().rect_filled(ib, 14, Color32::from_rgb(0x22, 0x28, 0x34));
                    icons::paint_at(ui.painter(), Icon::Base, ib.center(), 28.0, Color32::from_rgb(0xCD, 0xD3, 0xDE));
                }
                text_clipped(ui, Pos2::new(ib.right() + 14.0, r.center().y - 11.0), Align2::LEFT_CENTER, name, bold(19.0), TEXT, r.width() - ps - 118.0);
                let sub = model_label(f.model.as_deref()).unwrap_or_default();
                text(ui, Pos2::new(ib.right() + 14.0, r.center().y + 12.0), Align2::LEFT_CENTER, if sub.is_empty() { "HomeBase".into() } else { sub }, font(13.0), MUTED);
                route_chip(ui, Pos2::new(r.right(), r.center().y), self.route.as_deref());
                ui.add_space(12.0);
                let (t, c) = match self.route.as_deref() {
                    Some("local") => ("Online · connected over this network".to_string(), LOCAL),
                    Some("remote") => ("Online · connected over the internet, directly".into(), REMOTE),
                    Some("relay") => ("Online · connected through a eufy relay".into(), REMOTE),
                    _ => match &self.stage {
                        Some(s) if s.stage != "closed" => (stage_text(&s.stage).into(), WARN),
                        _ => ("Not connected right now".into(), MUTED),
                    },
                };
                let (sr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
                ui.painter().circle_filled(Pos2::new(sr.left() + 4.0, sr.center().y), 4.0, c);
                text(ui, Pos2::new(sr.left() + 16.0, sr.center().y), Align2::LEFT_CENTER, t, font(13.5), c);
                let disk = self.storage.as_ref().and_then(|s| s.disks.iter().find(|d| d.kind == "hdd").or(s.disks.first()));
                let chips: Vec<String> = [
                    f.guard.as_ref().map(|g| format!("Guard: {g}")),
                    (cameras > 0).then(|| plural(cameras, "camera")),
                    disk.and_then(|d| d.free_mb).map(|v| format!("{} free", size(v))),
                    f.firmware.as_ref().map(|v| format!("Firmware {v}")),
                ].into_iter().flatten().collect();
                if !chips.is_empty() {
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                        for c in chips {
                            egui::Frame::new().fill(PANEL2).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 5)).show(ui, |ui| {
                                ui.add(egui::Label::new(egui::RichText::new(c).font(font(12.5)).color(TEXT)).selectable(false));
                            });
                        }
                    });
                }
            });
        });
    }

    fn connection(&self, ui: &mut Ui, attached: &[Device]) {
        let (path, tint) = match self.route.as_deref() {
            Some("local") => ("Local network (straight to the HomeBase)".to_string(), LOCAL),
            Some("remote") => ("Internet, direct to the HomeBase".into(), REMOTE),
            Some("relay") => ("Internet, through a eufy relay".into(), REMOTE),
            _ => (self.stage.as_ref().filter(|s| s.stage != "closed").map(|s| stage_text(&s.stage).to_string()).unwrap_or("Not connected".into()), MUTED),
        };
        ui.add_space(4.0);
        let l = self.link.as_ref();
        let local = self.route.as_deref() == Some("local");
        let ic = |label: &str| fact_icon(label, "", false, local);
        info_row_icon(ui, ic("Path"), true, "Path", &path, Some(tint), false);
        info_row_icon(ui, ic("Round trip"), true, "Round trip", &l.and_then(|l| l.rtt_ms).map(|v| format!("{v} ms")).unwrap_or("—".into()), None, false);
        info_row_icon(ui, ic("Sessions"), true, "Sessions", &l.map(|l| l.sessions.to_string()).unwrap_or("0".into()), None, false);
        info_row_icon(ui, ic("Received"), true, "Received", &l.map(|l| format!("{} packets · {}", l.datagrams, bytes(l.bytes))).unwrap_or("—".into()), None, false);
        info_row_icon(ui, ic("Lost packets"), true, "Lost packets", &l.map(|l| l.gaps.to_string()).unwrap_or("—".into()), l.filter(|l| l.gaps > 0).map(|_| WARN), false);
        if !self.sessions.is_empty() {
            let n2 = self.sessions.iter().filter(|s| s.level2).count();
            let enc = if n2 == self.sessions.len() { "Level 2 (AES-GCM session key)".to_string() } else if n2 > 0 { format!("Level 2 on {n2} of {}", self.sessions.len()) } else { "Level 1".into() };
            info_row_icon(ui, ic("Encryption"), true, "Encryption", &enc, None, false);
        }
        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 6)).show(ui, |ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
            text(ui, Pos2::new(r.left(), r.center().y), Align2::LEFT_CENTER, "Round trip, last minute", font(12.0), MUTED);
            text(ui, Pos2::new(r.right(), r.center().y), Align2::RIGHT_CENTER, l.and_then(|l| l.rtt_ms).map(|v| format!("{v} ms")).unwrap_or("—".into()), bold(12.0), if self.route.is_some() { tint } else { REMOTE });
            let (g, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
            sparkline(ui, g, &self.rtt, self.samples, if self.route.is_some() { tint } else { REMOTE });
        });
        let now = util::now_ms();
        for s in &self.sessions {
            row_divider(ui);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(egui::RichText::new(session_name(&s.label, attached)).font(font(13.5)).color(TEXT)));
                let up = if s.connected_at_ms > 0 { format!("up {}", duration(now - s.connected_at_ms)) } else { "connecting".into() };
                let parts: Vec<String> = [Some(path_name(s.path.as_deref()).to_string()), s.peer.clone(), s.rtt_ms.map(|v| format!("{v} ms")), Some(up), Some(bytes(s.bytes)), (s.gaps > 0).then(|| format!("{} lost", s.gaps))].into_iter().flatten().collect();
                ui.add(egui::Label::new(egui::RichText::new(parts.join(" · ")).font(font(12.5)).color(MUTED)));
            });
        }
        ui.add_space(4.0);
    }

    /// Returns whether "Try again" was clicked.
    fn storage_card(&self, ui: &mut Ui) -> bool {
        let mut retry = false;
        match &self.storage {
            Some(s) if !s.disks.is_empty() => {
                for (i, d) in s.disks.iter().enumerate() {
                    if i > 0 {
                        row_divider(ui);
                    }
                    disk(ui, d);
                }
            }
            _ if self.storage_loading => {
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
                spinner(ui, Pos2::new(r.left() + 22.0, r.center().y), 7.0, ACCENT, 2.0);
                text(ui, Pos2::new(r.left() + 40.0, r.center().y), Align2::LEFT_CENTER, "Asking the HomeBase…", font(14.0), MUTED);
            }
            Some(_) => {
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
                text(ui, Pos2::new(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, "The HomeBase reported no storage.", font(14.0), MUTED);
            }
            None => {
                egui::Frame::new().inner_margin(14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    para(ui, &format!("Couldn't read the storage: {}", self.storage_error.as_deref().unwrap_or("no answer")), 13.5, MUTED);
                    ui.add_space(6.0);
                    let (r, _) = ui.allocate_exact_size(Vec2::new(90.0, 26.0), Sense::hover());
                    let resp = click(ui, r, Id::unique("hb-storage-retry"));
                    ui.painter().rect_filled(r, 8, hover_tint(&resp));
                    text(ui, Pos2::new(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, "Try again", bold(14.0), ACCENT);
                    retry = resp.clicked();
                });
            }
        }
        retry
    }
}

/// A centred, scrolling column (max 720 points) for the info pages.
pub fn page_column(ui: &mut Ui, id: &str, body: impl FnOnce(&mut Ui)) {
    let full = ui.available_width();
    let col = full.min(720.0);
    let x0 = ui.max_rect().left() + (full - col) / 2.0;
    egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| {
        let r = Rect::from_min_size(Pos2::new(x0 + 16.0, ui.cursor().top() + 4.0), Vec2::new(col - 32.0, 100_000.0));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.spacing_mut().item_spacing.y = 0.0;
        body(&mut c);
        c.add_space(24.0);
        let h = c.min_rect().height() + 4.0;
        ui.allocate_space(Vec2::new(full, h));
    });
}

pub fn rows(ui: &mut Ui, facts: &[Fact], mono: bool) {
    ui.add_space(4.0);
    for f in facts {
        info_row(ui, &f.label, &f.value, f.color, mono);
    }
    ui.add_space(4.0);
}

/// [`rows`] (not mono) with each fact's icon ([`fact_icon`]); when any has one, all keep the slot so the labels line
/// up. `camera`: a camera's page (its Model is a camera); `route`: the live route ("local" picks home over globe).
pub fn fact_rows(ui: &mut Ui, facts: &[Fact], camera: bool, route: Option<&str>) {
    let icons: Vec<Option<Icon>> = facts.iter().map(|f| fact_icon(&f.label, &f.value, camera, route == Some("local"))).collect();
    let slot = icons.iter().any(Option::is_some);
    ui.add_space(4.0);
    for (f, i) in facts.iter().zip(icons) {
        info_row_icon(ui, i, slot, &f.label, &f.value, f.color, false);
    }
    ui.add_space(4.0);
}

/// The icon of an info row, by its label (the same table as Android's and the web's `factIcon`).
pub fn fact_icon(label: &str, value: &str, camera: bool, local: bool) -> Option<Icon> {
    use Icon::*;
    if label.starts_with("Version (") {
        return Some(Chip);
    }
    Some(match label {
        "State" => Power,
        "Power" => if value == "Wired" { Plug } else { Battery },
        "Model" => if camera { Cams } else { Base },
        "Reached" | "Path" => if local { Home } else { Globe },
        "Signal" | "Wi-Fi signal" | "Wi-Fi network" | "Wi-Fi MAC" | "Wifi rssi" => Wifi,
        "Firmware update" | "Received" => Download,
        "Added to the account" | "Bound" | "Firmware released" | "Secondary firmware released" => Calendar,
        "Cloud record updated" => Refresh,
        "Reached at" | "IP address" | "LAN address" | "IP address (reported)" | "IP address (record)" | "Local IP (record)" => Network,
        "Channel on the HomeBase" | "HomeBase" => Base,
        "Bluetooth MAC" => Bluetooth,
        "WAN mode" => Globe,
        "Serial number" | "Device type" | "SKU" | "Lot" | "Cloud device id" => Tag,
        "Firmware" | "Secondary firmware" | "System version" | "Hardware version" | "Secondary hardware" | "WebRTC SDK" => Chip,
        "Guard mode" | "Current mode" => Shield,
        "Alarm tone" | "Alarm volume" | "Prompt volume" => Sound,
        "Cloud connection" => Cloud,
        "Time zone" => Clock,
        "Round trip" => Timer,
        "Sessions" => Link,
        "Lost packets" => Alert,
        "Encryption" => Lock,
        "Health" => Pulse,
        "Drive status" | "Work status" => Drive,
        // Readings (labels from the property keys).
        "Battery" => Battery,
        "Night vision" => Moon,
        "Motion detection" => Walk,
        "Status led" | "Led status" => Bulb,
        _ => return None,
    })
}

pub fn sub_head(ui: &mut Ui, icon: Icon, s: &str) {
    row_divider(ui);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    icons::paint_at(ui.painter(), icon, Pos2::new(r.left() + 23.0, r.bottom() - 9.0), 18.0, MUTED);
    text(ui, Pos2::new(r.left() + 42.0, r.bottom() - 9.0), Align2::LEFT_CENTER, s.to_uppercase(), bold(11.5), MUTED);
}

/// The "show everything else" expander.
pub fn all_info(ui: &mut Ui, open: &mut bool, params: &[Fact], record: &[Fact], extra: Vec<Fact>) {
    let count = params.len() + record.len() + extra.len();
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::hover());
    let resp = click(ui, r, Id::unique("all-info"));
    if resp.hovered() {
        ui.painter().rect_filled(r.shrink(1.0), 14, white(0x08));
    }
    icons::paint_at(ui.painter(), Icon::List, Pos2::new(r.left() + 23.0, r.center().y), 18.0, MUTED);
    text(ui, Pos2::new(r.left() + 42.0, r.center().y - 9.0), Align2::LEFT_CENTER, if *open { "Hide the rest" } else { "Show everything else" }, font(15.0), TEXT);
    text(ui, Pos2::new(r.left() + 42.0, r.center().y + 11.0), Align2::LEFT_CENTER, format!("{count} more fields from the cloud and the HomeBase"), font(12.5), MUTED);
    icons::paint_at(ui.painter(), if *open { Icon::Up } else { Icon::Down }, Pos2::new(r.right() - 22.0, r.center().y), 18.0, MUTED);
    if resp.clicked() {
        *open = !*open;
    }
    if *open {
        if !params.is_empty() {
            sub_head(ui, Icon::Cloud, "Cloud params");
            rows(ui, params, false);
        }
        if !record.is_empty() {
            sub_head(ui, Icon::List, "Device record");
            rows(ui, record, false);
        }
        if !extra.is_empty() {
            sub_head(ui, Icon::Drive, "Storage answer");
            rows(ui, &extra, false);
        }
        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| para(ui, "Passwords, keys, P2P ids and account details are never shown.", 12.0, MUTED));
    }
}

fn route_chip(ui: &Ui, right_center: Pos2, route: Option<&str>) {
    let Some(route) = route else {
        let w = text_width(ui, "Offline", bold(13.0)) + 18.0;
        let r = Rect::from_min_size(Pos2::new(right_center.x - w, right_center.y - 13.0), Vec2::new(w, 26.0));
        ui.painter().rect_filled(r, 12, PANEL2);
        text(ui, r.center(), Align2::CENTER_CENTER, "Offline", bold(13.0), MUTED);
        return;
    };
    let local = route == "local";
    let label = match route { "local" => "Local", "relay" => "Relay", _ => "Remote" };
    let tint = if local { LOCAL } else { REMOTE };
    let w = text_width(ui, label, bold(13.0)) + 41.0;
    let r = Rect::from_min_size(Pos2::new(right_center.x - w, right_center.y - 13.0), Vec2::new(w, 26.0));
    ui.painter().rect_filled(r, 12, alpha(tint, 0.16));
    ui.painter().rect_stroke(r, 12, Stroke::new(1.0, alpha(tint, 0.55)), StrokeKind::Inside);
    icons::paint_at(ui.painter(), if local { Icon::Home } else { Icon::Globe }, Pos2::new(r.left() + 18.0, r.center().y), 18.0, tint);
    text(ui, Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, label, bold(13.0), tint);
}

fn disk(ui: &mut Ui, d: &StorageDisk) {
    let title = match d.kind.as_str() { "emmc" => "Built-in storage (eMMC)", "hdd" => "Hard drive", _ => "Removable drive" };
    let total = d.total_mb.unwrap_or(0.0);
    let sys = d.system_mb.unwrap_or(0.0).max(0.0);
    let free = d.free_mb.unwrap_or(0.0).max(0.0);
    let video = d.video_mb.unwrap_or(total - sys - free).max(0.0);
    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
        icons::paint_at(ui.painter(), Icon::Drive, Pos2::new(r.left() + 9.0, r.center().y), 18.0, MUTED);
        text(ui, Pos2::new(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, title, font(15.0), TEXT);
        if total > 0.0 {
            text(ui, Pos2::new(r.right(), r.center().y), Align2::RIGHT_CENTER, format!("{} free of {}", size(free), size(total)), font(13.0), MUTED);
        }
        if let Some(m) = &d.model {
            egui::Frame::new().inner_margin(egui::Margin { left: 28, ..Default::default() }).show(ui, |ui| para(ui, m, 12.5, MUTED));
        }
        if total > 0.0 {
            let (b, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), Sense::hover());
            ui.painter().rect_filled(b, 5, PANEL2);
            let vw = (video / total).clamp(0.0, 1.0) as f32 * b.width();
            let sw = (sys / total).clamp(0.0, 1.0) as f32 * b.width();
            ui.painter().rect_filled(Rect::from_min_size(b.min, Vec2::new(vw, b.height())), 5, ACCENT);
            ui.painter().rect_filled(Rect::from_min_size(b.min + Vec2::new(vw, 0.0), Vec2::new(sw.min(b.width() - vw), b.height())), 0, Color32::from_rgb(0x59, 0x60, 0x6E));
            let (lr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
            let mut x = lr.left();
            for (c, s) in [(ACCENT, format!("Recordings {}", size(video))), (Color32::from_rgb(0x59, 0x60, 0x6E), format!("System {}", size(sys))), (PANEL2, format!("Free {}", size(free)))] {
                if s.starts_with("System") && sys <= 0.0 {
                    continue;
                }
                ui.painter().circle_filled(Pos2::new(x + 4.0, lr.center().y), 4.0, c);
                let t = text(ui, Pos2::new(x + 13.0, lr.center().y), Align2::LEFT_CENTER, s, font(12.0), MUTED);
                x = t.right() + 14.0;
            }
        }
        let mini = |ui: &mut Ui, l: &str, v: String, c: Color32| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
            if let Some(i) = fact_icon(l, "", false, false) {
                icons::paint_at(ui.painter(), i, Pos2::new(r.left() + 9.0, r.center().y), 18.0, MUTED);
            }
            text(ui, Pos2::new(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, l, font(13.0), MUTED);
            text(ui, Pos2::new(r.right(), r.center().y), Align2::RIGHT_CENTER, v, font(13.0), c);
        };
        if let Some(h) = d.health {
            mini(ui, "Health", if (0..=2).contains(&h) { "No problems reported".into() } else { format!("Needs attention ({h})") }, if (0..=2).contains(&h) { OK } else { WARN });
        }
        if let Some(p) = d.parted_status {
            mini(ui, "Drive status", parted_name(p), TEXT);
        }
        if let Some(w) = d.work_status.filter(|w| *w != 0) {
            mini(ui, "Work status", w.to_string(), TEXT);
        }
    });
}

fn attached_row(ui: &mut Ui, d: &Device) -> bool {
    let camera = d.kind == DeviceKind::Camera;
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::hover());
    let resp = if camera { click(ui, r, Id::unique(("hb-att", &d.sn))) } else { ui.interact(r, Id::unique(("hb-att", &d.sn)), Sense::hover()) };
    if camera && resp.hovered() {
        ui.painter().rect_filled(r, 0, white(0x08));
    }
    let ib = Rect::from_min_size(Pos2::new(r.left() + 14.0, r.center().y - 18.0), Vec2::splat(36.0));
    if !crate::device_pics::paint(ui, &d.model, ib.expand(2.0)) {
        ui.painter().rect_filled(ib, 10, PANEL2);
        icons::paint_at(ui.painter(), if camera { Icon::Cams } else if d.kind == DeviceKind::Lock { Icon::Lock } else { Icon::Base }, ib.center(), 19.0, Color32::from_rgb(0xB9, 0xC0, 0xCD));
    }
    let mut x = ib.right() + 12.0;
    if camera {
        let c = match d.state() { CameraState::On => OK, CameraState::Off => Color32::from_rgb(0x59, 0x60, 0x6E), CameraState::Offline => BAD };
        ui.painter().circle_filled(Pos2::new(x + 3.5, r.center().y - 9.0), 3.5, c);
        x += 14.0;
    }
    let right_w = if camera { 120.0 } else { 0.0 };
    text_clipped(ui, Pos2::new(x, r.center().y - 9.0), Align2::LEFT_CENTER, &d.name, font(14.5), TEXT, r.right() - x - right_w);
    let state = if !camera { None } else { match d.state() { CameraState::On => None, CameraState::Off => Some("switched off"), CameraState::Offline => Some("offline") } };
    let parts: Vec<String> = [(!d.model.is_empty()).then(|| d.model.clone()), d.channel.map(|c| format!("channel {c}")), d.battery().map(|b| format!("{b}%")), d.wifi_rssi().filter(|v| *v > -100).map(|v| format!("{v} dBm")), state.map(str::to_string)].into_iter().flatten().collect();
    text_clipped(ui, Pos2::new(ib.right() + 12.0, r.center().y + 10.0), Align2::LEFT_CENTER, &parts.join(" · "), font(12.5), MUTED, r.right() - ib.right() - 12.0 - right_w);
    if camera {
        icons::paint_at(ui.painter(), Icon::Right, Pos2::new(r.right() - 22.0, r.center().y), 18.0, MUTED);
        text(ui, Pos2::new(r.right() - 34.0, r.center().y), Align2::RIGHT_CENTER, if d.state() == CameraState::On { "Live" } else { "Recordings" }, bold(13.0), ACCENT);
    }
    camera && resp.clicked()
}

/// The cloud facts sorted into the page's cards; whatever no card uses goes to "All info".
pub struct HbFacts {
    pub model: Option<String>,
    pub model_name: Option<String>,
    pub guard: Option<String>,
    pub firmware: Option<String>,
    pub status: Vec<Fact>,
    pub network: Vec<Fact>,
    pub hardware: Vec<Fact>,
    pub raw_params: Vec<Fact>,
    pub raw_record: Vec<Fact>,
}

/// Reads record fields and params, remembering which were used.
pub struct Picker<'a> {
    pub d: Option<&'a StationDetails>,
    pub used_p: HashSet<i32>,
    pub used_r: HashSet<String>,
}

impl<'a> Picker<'a> {
    pub fn new(d: Option<&'a StationDetails>) -> Self { Picker { d, used_p: HashSet::new(), used_r: HashSet::new() } }
    pub fn p(&mut self, id: i32) -> Option<String> {
        let v = self.d?.params.iter().find(|p| p.id == id).map(|p| p.value.clone()).filter(|v| !v.trim().is_empty())?;
        self.used_p.insert(id);
        Some(v)
    }
    pub fn r(&mut self, keys: &[&str]) -> Option<String> {
        for k in keys {
            if let Some(v) = self.d.and_then(|d| d.record.get(*k)).filter(|v| !v.trim().is_empty()) {
                self.used_r.insert(k.to_string());
                return Some(v.clone());
            }
        }
        None
    }
    pub fn rest(&self) -> (Vec<Fact>, Vec<Fact>) {
        let Some(d) = self.d else { return (vec![], vec![]) };
        let params = d.params.iter().filter(|p| !self.used_p.contains(&p.id)).map(|sp| {
            let label = [sp.name.clone(), Some(format!("#{}", sp.id))].into_iter().flatten().collect::<Vec<_>>().join(" ");
            fact(&label, sp.value.clone() + &sp.updated_sec.map(|u| format!("  ({})", date_text(&u.to_string()))).unwrap_or_default())
        }).collect();
        let record = d.record.iter().filter(|(k, _)| !self.used_r.contains(*k)).map(|(k, v)| fact(k, if k.ends_with("_time") && !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) { format!("{v} ({})", date_text(v)) } else { v.clone() })).collect();
        (params, record)
    }
}

pub fn push(v: &mut Vec<Fact>, label: &str, value: Option<String>) {
    if let Some(x) = value {
        v.push(fact(label, x));
    }
}

impl HbFacts {
    pub fn of(sn: &str, device: Option<&Device>, d: Option<&StationDetails>) -> HbFacts {
        let mut k = Picker::new(d);
        k.r(&["device_name", "device_sn"]);
        let model = k.r(&["device_model"]).or_else(|| device.map(|d| d.model.clone()).filter(|m| !m.is_empty()));
        let guard = k.p(1224).map(|g| guard_name(&g));
        let firmware = k.r(&["main_sw_version"]);
        let mut status = vec![];
        push(&mut status, "Guard mode", guard.clone());
        push(&mut status, "Current mode", k.p(1151).map(|g| guard_name(&g)));
        push(&mut status, "Alarm tone", k.p(1281).map(|v| format!("Tone {v}")));
        push(&mut status, "Alarm volume", k.p(1508));
        push(&mut status, "Prompt volume", k.p(1292));
        push(&mut status, "Cloud connection", k.p(1182).map(|v| yes_no(&v, "Connected", "Not connected")));
        push(&mut status, "Firmware update", update_text(&[k.r(&["needUpdate", "need_update"]), k.p(1133)]));
        let tz = k.r(&["time_zone"]).or_else(|| k.p(1215));
        push(&mut status, "Time zone", tz.map(|v| v.split('|').next().unwrap_or("").split(',').next().unwrap_or("").to_string()));
        push(&mut status, "Added to the account", k.r(&["create_time"]).filter(|v| v.parse::<i64>().map(|n| n > 0).unwrap_or(true)).map(|v| date_text(&v)));
        push(&mut status, "Cloud record updated", k.r(&["update_time"]).filter(|v| v.parse::<i64>().map(|n| n > 0).unwrap_or(true)).map(|v| date_text(&v)));
        push(&mut status, "Bound", k.r(&["bind_time"]).map(|v| date_text(&v)));
        let mut network = vec![];
        push(&mut network, "LAN address", d.and_then(|d| d.lan_ip.clone()));
        push(&mut network, "IP address (reported)", k.p(1176));
        push(&mut network, "Local IP (record)", k.r(&["local_ip"]));
        push(&mut network, "IP address (record)", k.r(&["ip_addr"]));
        let hb_wifi = k.p(1264);
        let ssid = k.r(&["wifi_ssid"]).or_else(|| k.p(6200)).or_else(|| hb_wifi.and_then(|w| w.split("\"ssid\"").nth(1).and_then(|s| s.split('"').nth(1)).map(str::to_string)));
        push(&mut network, "Wi-Fi network", ssid);
        let sig = k.p(1142).or_else(|| k.p(1141));
        push(&mut network, "Wi-Fi signal", sig.map(|v| format!("{v} dBm")));
        push(&mut network, "WAN mode", k.p(1265));
        push(&mut network, "Wi-Fi MAC", k.r(&["wifi_mac", "station_conn.wifi_mac"]));
        push(&mut network, "Sub-GHz radio MAC", k.r(&["sub1g_mac"]));
        push(&mut network, "Bluetooth MAC", k.r(&["bt_mac", "station_conn.bt_mac"]));
        let mut hardware = vec![];
        let mn = model_name(model.as_deref());
        push(&mut hardware, "Model", model_label(model.as_deref()));
        push(&mut hardware, "Serial number", Some(d.map(|d| d.sn.clone()).unwrap_or_else(|| sn.to_string())));
        push(&mut hardware, "Firmware", firmware.clone());
        push(&mut hardware, "Firmware released", k.r(&["main_sw_time"]).map(|v| date_text(&v)));
        push(&mut hardware, "Secondary firmware", k.r(&["sec_sw_version"]));
        push(&mut hardware, "Secondary firmware released", k.r(&["sec_sw_time"]).map(|v| date_text(&v)));
        push(&mut hardware, "System version", k.p(7013));
        for id in [1074, 5006, 5007, 5008, 5009, 5010, 5011, 5012] {
            let v = k.p(id);
            push(&mut hardware, &format!("Version ({id})"), v);
        }
        push(&mut hardware, "Hardware version", k.r(&["main_hw_version", "station_conn.main_hw_version"]));
        push(&mut hardware, "Secondary hardware", k.r(&["sec_hw_version"]));
        push(&mut hardware, "Device type", k.r(&["device_type"]));
        push(&mut hardware, "SKU", k.r(&["sku_number"]));
        push(&mut hardware, "Lot", k.r(&["lot_number"]));
        push(&mut hardware, "Cloud device id", k.r(&["device_id"]));
        let (raw_params, raw_record) = k.rest();
        HbFacts { model, model_name: mn, guard, firmware, status, network, hardware, raw_params, raw_record }
    }
}

/// eufy's own product names by model code (from its app's device plugins).
const MODEL_NAMES: &[(&str, &str)] = &[
    ("T8001", "HomeBase"), ("T8002", "HomeBase E"), ("T8010", "HomeBase 2"), ("T8020", "Wi-Fi Doorbell Chime"),
    ("T8021", "Wi-Fi Bridge & Doorbell Chime"), ("T8023", "MiniBase Chime"), ("T8024", "Video Doorbell Chime (WiFi Repeater)"), ("T8025", "HomeBase Mini"),
    ("T8026", "Wi-Fi Doorbell Chime 2"), ("T8028", "eufy Doorbell Chime mini"), ("T8030", "HomeBase 3"), ("T8111", "eufyCam"),
    ("T8112", "eufyCam E"), ("T8113", "eufyCam 2C"), ("T8114", "eufyCam 2"), ("T8115", "eufyCam C38"),
    ("T8119", "eufyCam C33"), ("T8122", "SoloCam L20"), ("T8123", "SoloCam L40"), ("T8124", "SoloCam S40"),
    ("T8124R", "SoloCam S230"), ("T8126", "eufy 4G LTE Cam E10"), ("T8130", "SoloCam E20"), ("T8131", "SoloCam E40"),
    ("T8134", "SoloCam C20"), ("T8140", "eufyCam 2 Pro"), ("T8142", "eufyCam 2C Pro"), ("T8144", "eufyCam E40"),
    ("T814X", "eufyCam C37"), ("T8150", "4G Starlight Camera"), ("T8151", "4G Starlight Camera"), ("T8160", "eufyCam 3"),
    ("T8161", "eufyCam 3C"), ("T8162", "eufyCam S3 Pro"), ("T8165", "eufyCam C39"), ("T8170", "SoloCam S340"), ("T8170E", "SoloCam S340"),
    ("T8171", "eufy SoloCam E30"), ("T8172", "eufyCam S4"), ("T8173", "SoloCam E42"), ("T8174", "eufyCam E52"),
    ("T817L", "eufyCam C31"), ("T8180", "SoloCam E50"), ("T8191", "SoloCam E60"), ("T81A0", "Solar Wall Light Cam S120"),
    ("T8200", "Video Doorbell 2K"), ("T8200X", "Video Doorbell 2K"), ("T8201", "Video Doorbell 1080p"), ("T8201X", "Video Doorbell 1080p"),
    ("T8202", "Video Doorbell 2C"), ("T8203", "Video Doorbell Dual (Wired)"), ("T8210", "Video Doorbell 2K"), ("T8210C", "Video Doorbell 2K"),
    ("T8213", "Video Doorbell Dual S330"), ("T8214", "Video Doorbell E340"), ("T8215", "Video Doorbell S4"), ("T8217", "Video Doorbell C45"),
    ("T8220", "Video Doorbell 1080p slim"), ("T8221", "Video Doorbell 2E"), ("T8222", "Video Doorbell 1080p"), ("T8223", "Video Doorbell C31"),
    ("T8224", "Video Doorbell C30"), ("T8400", "Indoor Cam 2K"), ("T8401", "Indoor Cam 1080p"), ("T8404", "Window Camera E10"),
    ("T8410", "Indoor Cam Pan&Tilt 2K"), ("T8410C", "Indoor Cam Pan&Tilt 2K"), ("T8411", "Indoor Cam Pan&Tilt 1080p"), ("T8414", "Indoor Cam Mini"),
    ("T8416", "4K Indoor Cam Dual"), ("T8417", "Indoor Cam Pan&Tilt 4K"), ("T8419", "IndoorCam C210"), ("T8420", "Floodlight Cam 1080p"),
    ("T8420X", "Floodlight Cam 1080p"), ("T8422", "Floodlight Cam E"), ("T8423", "Floodlight Cam 2 Pro"), ("T8424", "Floodlight Cam 2K"),
    ("T8425", "Floodlight Cam E340"), ("T8426", "Floodlight Cam E30"), ("T8441", "Outdoor Cam Pro"), ("T8442", "Outdoor Cam"),
    ("T8450", "Garage Door Sensor"), ("T8452", "Floodlight Cam 2 Pro"), ("T8453", "Garage-Control Cam Plus"), ("T8480", "Things Cam X7"),
    ("T84A1", "Wall Light Cam S100"), ("T8500", "Smart Lock C100"), ("T8501", "Smart Lock C110"), ("T8502", "Smart Lock C210"),
    ("T8503", "Retrofit Smart Lock R10"), ("T8504", "Retrofit Smart Lock R20"), ("T8506", "Smart Lock C220"), ("T8510", "Smart Lock E130"),
    ("T8520", "Smart Lock S230"), ("T8520P", "Smart Lock S231"), ("T8530", "Video Smart Lock S330"), ("T8531", "Video Smart Lock E330"),
    ("T8532", "Smart Lock E38"), ("T853A", "Video Smart Lock S330"), ("T85D0", "Smart Lock C30"), ("T85D2", "Smart Lock C34"),
    ("T85F0", "Smart Lock E31"), ("T85F1", "Smart Lock E30"), ("T85F3", "Smart Lock E33"), ("T85L0", "Lever Smart Lock C33"),
    ("T85L1", "Smart Lock C32"), ("T85M0", "FamiLock E40"), ("T85M1", "Smart Lock S4 Max"), ("T85P0", "FamiLock E34"),
    ("T85P1", "FamiLock E35"), ("T85V0", "FamiLock S3 Max"), ("T8600", "eufyCam Professional Solo"), ("T86C1", "eufy Wall Light Cam S4"),
    ("T86P2", "4G&Wi-Fi Spotlight Cam"), ("T87A0", "eufy Smart Display E10"), ("T8900", "Entry Sensor"), ("T8910", "Motion Sensor"),
    ("T8920", "Water and Freeze Sensor"), ("T8931", "Smoke Alarm Listener"), ("T8960", "Keypad"), ("T8970", "Siren"),
    ("T8B00", "SoloCam C210"), ("T8L60", "eufy TrackLight Cam S1"), ("T8W11", "IndoorCam C220"), ("T8W11C", "IndoorCam C220"),
    ("T9000", "HomeBase Professional S1"), ("T90E0", "eufy Entry Sensor E20"), ("T90F0", "eufy Flood&Freeze Sensor E20"), ("T90G0", "eufy Glass Break Sensor E10"),
    ("T90K0", "eufy Key Fob E10"), ("T90M0", "eufy Motion Sensor E20"), ("T90P0", "eufy Panic Button E10"), ("T90R0", "eufy Indoor Siren E20"),
    ("T90R1", "Outdoor Siren E20"), ("T90S0", "eufy Smoke Sensor E10"),
];

/// "T8172" → "eufyCam S4"; None when eufy has no name for it. A longer code falls back to its first five characters.
pub fn model_name(model: Option<&str>) -> Option<String> {
    let m = model?.trim().to_uppercase();
    let find = |c: &str| MODEL_NAMES.iter().find(|(k, _)| *k == c).map(|(_, v)| v.to_string());
    find(&m).or_else(|| find(m.get(..5)?))
}

/// "eufyCam S4 (T8172)": the name people know, the code in brackets; just the code when there's no name.
pub fn model_label(model: Option<&str>) -> Option<String> {
    let m = model?.trim();
    if m.is_empty() { return None; }
    Some(match model_name(Some(m)) { Some(n) => format!("{n} ({m})"), None => m.to_string() })
}

fn guard_name(v: &str) -> String {
    match v.trim() { "0" => "Away", "1" => "Home", "2" => "Schedule", "3" => "Custom 1", "4" => "Custom 2", "5" => "Custom 3", "6" => "Off", "47" => "Geofencing", "63" => "Disarmed", o => return format!("Mode {o}") }.into()
}

/// The cloud's `needUpdate` and the HomeBase's own report (param 1133 for itself, 1134 for a camera): either can say so.
pub fn update_text(vs: &[Option<String>]) -> Option<String> {
    let got: Vec<&String> = vs.iter().flatten().collect();
    if got.is_empty() { return None; }
    Some(if got.iter().any(|v| yes_no(v, "1", "0") == "1") { "Available" } else { "Up to date" }.into())
}

pub fn yes_no(v: &str, yes: &str, no: &str) -> String {
    match v.trim().to_lowercase().as_str() { "1" | "true" => yes.into(), "0" | "false" => no.into(), _ => v.into() }
}

fn parted_name(s: i32) -> String {
    match s { 0 => "No drive", 1 => "Ready", 2 => "Formatting", 3 => "Not partitioned", 4 => "Not an eufy drive", 5 => "Not formatted", 6 => "Another user's drive", 7 => "Bad", 8 => "Waiting for network", 9 => "Partitioned", 10 => "Mounting", o => return format!("Status {o}") }.into()
}

fn stage_text(s: &str) -> &'static str {
    match s { "looking" => "Connecting · looking for the HomeBase", "punching" => "Connecting · trying a direct path", "relay" => "Connecting · through a eufy relay", "securing" => "Connecting · securing the session", "connected" => "Connected", _ => "Not connected" }
}

pub fn path_name(p: Option<&str>) -> &'static str {
    match p { Some("LAN") => "local network", Some("direct") => "internet, direct", Some("relay") => "eufy relay", _ => "connecting" }
}

fn session_name(label: &str, attached: &[Device]) -> String {
    let (tail, kind) = label.split_once('/').unwrap_or((label, ""));
    let what = match kind { "" | "ctl" => "Control".to_string(), "live" => "Live view".into(), "spare" => "Standby, ready for the next stream".into(), k => { let mut c = k.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() } };
    match attached.iter().find(|d| d.sn.ends_with(tail)) { Some(d) => format!("{what} · {}", d.name), None => what }
}

fn size(mb: f64) -> String {
    if mb >= 1024.0 * 1024.0 { format!("{:.2} TB", mb / 1024.0 / 1024.0) } else if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") }
}

fn bytes(b: i64) -> String {
    if b >= 1_000_000_000 { format!("{:.2} GB", b as f64 / 1e9) } else if b >= 1_000_000 { format!("{:.1} MB", b as f64 / 1e6) } else { format!("{:.0} KB", b as f64 / 1e3) }
}

fn duration(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    if s < 60 { format!("{s}s") } else if s < 3600 { format!("{}m {}s", s / 60, s % 60) } else { format!("{}h {}m", s / 3600, s / 60 % 60) }
}
