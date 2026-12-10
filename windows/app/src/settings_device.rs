//! The camera page's settings (Android's CameraSettingsSection.kt): what the HomeBase's param table says the camera is
//! set to, grouped Detection · Recording · Video · Indicators · Notifications, each one changeable; a row that opens the
//! activity zone editor ([`crate::zones`]); the notification snooze; and the S4's Wi-Fi signal test (read-only). A change is sent to the HomeBase and waits for its confirmation; the
//! value shown goes back (with the error under the row) when it fails. The core stores a confirmed change in eufy's
//! cloud copy too. Also the home card's snooze bell ([`snooze_bell`]) and motion-detection switch ([`motion_button`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Ui, Vec2};
use eufy_core::{ActivityZones, Backend, CameraSetting, CameraSettings, SettingKind, Snooze, ZoneLens};

use crate::icons::{self, Icon};
use crate::model::Model;
use crate::rt::{self, Tx};
use crate::theme::*;
use crate::widgets::*;

const GROUPS: [&str; 5] = ["Detection", "Recording", "Video", "Indicators", "Notifications"];

/// A setting's icon (the same map as Android's `settingIcon` and the web's `SETTING_ICON`).
pub fn setting_icon(key: &str) -> Icon {
    match key {
        "motionDetection" => Icon::Walk,
        "sensitivity" => Icon::Sliders,
        "detectionTypes" => Icon::Eye,
        "notifications" => Icon::Bell,
        "notifyTypes" => Icon::Filter,
        "clipLength" => Icon::Timer,
        "retrigger" => Icon::Hourglass,
        "endClipEarly" => Icon::Stop,
        "preRecord" => Icon::Replay,
        "audioRecording" => Icon::Mic,
        "continuous" => Icon::Clock,
        "snapshot" => Icon::Camera,
        "liveResolution" => Icon::Resolution,
        "statusLed" => Icon::Bulb,
        _ => Icon::Settings,
    }
}

/// A Flags setting's option icon (its event type), by value.
fn flag_icon(key: &str, value: i64) -> Option<Icon> {
    Some(match (key, value) {
        ("detectionTypes", 3) | ("notifyTypes", 2) => Icon::Person,
        ("detectionTypes", 4) | ("notifyTypes", 512) => Icon::Vehicle,
        ("detectionTypes", 8) | ("notifyTypes", 4) => Icon::Pet,
        ("detectionTypes", 32768) | ("notifyTypes", 1) => Icon::Motion,
        ("notifyTypes", 16) => Icon::Sound,
        ("notifyTypes", 65536) => Icon::Face,
        _ => return None,
    })
}

/// A settings group's (section title's) icon.
fn group_icon(g: &str) -> Option<Icon> {
    Some(match g {
        "Detection" => Icon::Walk,
        "Recording" => Icon::Record,
        "Video" => Icon::Resolution,
        "Indicators" => Icon::Bulb,
        "Notifications" => Icon::Bell,
        _ => return None,
    })
}

/// Snooze lengths offered (minutes, label): the ones the eufy app offers.
pub const SNOOZE_CHOICES: [(i64, &str); 6] = [(15, "15 minutes"), (30, "30 minutes"), (60, "1 hour"), (120, "2 hours"), (360, "6 hours"), (720, "12 hours")];

fn now_sec() -> i64 { chrono::Utc::now().timestamp() }

/// "Snoozed until 3:45 PM" (local time; "tomorrow" when it runs past midnight).
pub fn until_text(s: &Snooze) -> String {
    use chrono::TimeZone;
    let Some(t) = chrono::Local.timestamp_opt(s.until_sec(), 0).single() else { return "Snoozed".into() };
    let today = chrono::Local::now().date_naive();
    let day = if t.date_naive() == today { String::new() } else if t.date_naive() == today.succ_opt().unwrap_or(today) { " tomorrow".into() } else { format!(" {}", t.format("%b %-d")) };
    format!("Snoozed until {}{day}", t.format("%-I:%M %p"))
}

// ---- snoozes known to the app (camera page and home cards) ------------------------------------------------

enum SnoozeMsg {
    Known { sn: String, can: bool, snooze: Option<Snooze> },
    Done { sn: String, r: Result<Option<Snooze>, String> },
    /// The camera's motion detection as read.
    Motion { sn: String, on: bool },
    /// A switch from the home card finished; on failure it goes back to `prev`.
    MotionDone { sn: String, prev: bool, err: Option<String> },
}

#[derive(Default)]
struct Book {
    snoozes: HashMap<String, Option<Snooze>>,
    can: HashMap<String, bool>,
    asked: HashSet<String>,
    busy: HashSet<String>,
    errors: HashMap<String, String>,
    /// The home card whose snooze menu is open, and the frame it opened on.
    menu: Option<(String, u64)>,
    /// Motion detection per camera as last read or set here: the home card's quick switch and its "Detection off"
    /// badge. Turning detection off stops events (clips and alerts) but leaves the camera on.
    motion: HashMap<String, bool>,
    motion_busy: HashSet<String>,
    /// Why the card's last switch failed, and when.
    motion_failed: HashMap<String, (String, Instant)>,
    chan: Option<(Tx<SnoozeMsg>, Arc<Mutex<std::sync::mpsc::Receiver<SnoozeMsg>>>)>,
}

fn book() -> &'static Mutex<Book> {
    static B: OnceLock<Mutex<Book>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(Book::default()))
}

fn snooze_tx(ctx: &egui::Context) -> Tx<SnoozeMsg> {
    let mut b = book().lock().unwrap();
    if b.chan.is_none() {
        let (tx, rx) = rt::channel(ctx);
        b.chan = Some((tx, Arc::new(Mutex::new(rx))));
    }
    b.chan.as_ref().unwrap().0.clone()
}

fn poll_snoozes() {
    let rx = { book().lock().unwrap().chan.as_ref().map(|c| c.1.clone()) };
    let Some(rx) = rx else { return };
    let msgs: Vec<SnoozeMsg> = rx.lock().unwrap().try_iter().collect();
    let mut b = book().lock().unwrap();
    for m in msgs {
        match m {
            SnoozeMsg::Known { sn, can, snooze } => {
                b.can.insert(sn.clone(), can);
                b.snoozes.insert(sn, snooze);
            }
            SnoozeMsg::Done { sn, r } => {
                b.busy.remove(&sn);
                match r {
                    Ok(s) => { b.snoozes.insert(sn.clone(), s); b.errors.remove(&sn); }
                    Err(e) => { b.errors.insert(sn, e); }
                }
            }
            SnoozeMsg::Motion { sn, on } => {
                if !b.motion_busy.contains(&sn) { b.motion.insert(sn, on); }
            }
            SnoozeMsg::MotionDone { sn, prev, err } => {
                b.motion_busy.remove(&sn);
                if let Some(e) = err {
                    b.motion.insert(sn.clone(), prev);
                    b.motion_failed.insert(sn, (format!("Couldn't turn motion detection {}: {e}", if prev { "off" } else { "on" }), Instant::now()));
                }
            }
        }
    }
}

/// Read the camera's settings once (per run) for its home card: whether it can be snoozed, its snooze, its motion
/// detection.
fn ask_once(ctx: &egui::Context, m: &Model, sn: &str) {
    if !book().lock().unwrap().asked.insert(sn.to_string()) { return; }
    let (tx, b, sn2) = (snooze_tx(ctx), m.backend.clone(), sn.to_string());
    rt::spawn(async move {
        if let Ok(Some(s)) = b.camera_settings(&sn2, false).await {
            if let Some(v) = s.settings.iter().find(|x| x.key == "motionDetection").and_then(|x| x.value) {
                tx.send(SnoozeMsg::Motion { sn: sn2.clone(), on: v != 0 });
            }
            tx.send(SnoozeMsg::Known { sn: sn2, can: s.can_snooze, snooze: s.snooze });
        }
    });
}

/// Whether this camera's motion detection is known to be off (the home card's badge).
pub fn detection_off(sn: &str) -> bool { book().lock().unwrap().motion.get(sn) == Some(&false) }

/// The home card's motion-detection switch, centred at `center` (beside the snooze bell): one click turns detection
/// off (or back on) without switching the camera off: a walking figure, amber and struck through while off. Draws
/// nothing until the camera's setting is known (or for one without it); returns whether it drew. A failure goes back
/// and shows why in a pill above it (inside `card`) for a few seconds.
pub fn motion_button(ui: &mut Ui, m: &Model, sn: &str, center: Pos2, card: Rect) -> bool {
    poll_snoozes();
    let (on, busy, failed) = {
        let b = book().lock().unwrap();
        let failed = b.motion_failed.get(sn).filter(|(_, t)| t.elapsed() < Duration::from_secs(4)).map(|(e, _)| e.clone());
        (b.motion.get(sn).copied(), b.motion_busy.contains(sn), failed)
    };
    let Some(on) = on else {
        ask_once(ui.ctx(), m, sn);
        return false;
    };
    let r = Rect::from_center_size(center, Vec2::splat(26.0));
    let tip = if on { "Motion detection is on: click to turn it off" } else { "Motion detection is off: click to turn it on" };
    let resp = click(ui, r, Id::unique(("motion-btn", sn))).on_hover_text(tip);
    if resp.hovered() && !busy { ui.painter().rect_filled(r, 13, white(0x10)); }
    if busy {
        spinner(ui, center, 6.0, ACCENT, 2.0);
    } else if on {
        icons::paint_at(ui.painter(), Icon::Walk, center, 17.0, MUTED);
    } else {
        icons::paint_at(ui.painter(), Icon::WalkOff, center, 17.0, WARN);
    }
    if resp.clicked() && !busy {
        // Only ever from the user's click; shown at once, put back if the HomeBase refuses.
        {
            let mut b = book().lock().unwrap();
            b.motion_busy.insert(sn.to_string());
            b.motion.insert(sn.to_string(), !on);
            b.motion_failed.remove(sn);
        }
        let (tx, b, sn2) = (snooze_tx(ui.ctx()), m.backend.clone(), sn.to_string());
        rt::spawn(async move {
            let err = b.set_camera_setting(&sn2, "motionDetection", if on { 0 } else { 1 }).await.err().map(|e| e.to_string());
            tx.send(SnoozeMsg::MotionDone { sn: sn2, prev: on, err });
        });
    }
    if let Some(e) = failed {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        let f = bold(12.0);
        let w = (text_width(ui, &e, f.clone()) + 22.0).min(card.width() - 16.0);
        let right = r.right().min(card.right() - 8.0);
        let pr = Rect::from_min_max(Pos2::new((right - w).max(card.left() + 8.0), r.top() - 32.0), Pos2::new(right, r.top() - 6.0));
        ui.painter().rect_filled(pr, 13, Color32::from_rgba_unmultiplied(0x14, 0x16, 0x1C, 0xE6));
        ui.painter().rect_stroke(pr, 13, egui::Stroke::new(1.0, white(0x40)), egui::StrokeKind::Inside);
        text_clipped(ui, pr.center(), Align2::CENTER_CENTER, &e, f, Color32::from_rgb(0xFF, 0x8A, 0x83), pr.width() - 22.0);
    }
    true
}

fn active_snooze(sn: &str) -> Option<Snooze> {
    book().lock().unwrap().snoozes.get(sn).copied().flatten().filter(|s| s.until_sec() > now_sec())
}

/// Snooze (minutes > 0) or cancel (0): only ever from the user's click.
fn start_snooze(ctx: &egui::Context, backend: &Arc<Backend>, sn: &str, minutes: i64) {
    let tx = snooze_tx(ctx);
    {
        let mut b = book().lock().unwrap();
        if !b.busy.insert(sn.to_string()) { return; }
        b.errors.remove(sn);
    }
    let (b, sn) = (backend.clone(), sn.to_string());
    rt::spawn(async move {
        let r = b.snooze(&sn, minutes).await.map_err(|e| e.to_string());
        tx.send(SnoozeMsg::Done { sn, r });
    });
}

/// The home card's snooze bell, centred at `center`: muted bell (tap: snooze for…), amber struck bell when snoozed
/// (tap: until when, cancel). Draws nothing for a camera that can't be snoozed (asked once per camera).
pub fn snooze_bell(ui: &mut Ui, m: &Model, sn: &str, center: Pos2) -> bool {
    poll_snoozes();
    let (can, asked, busy) = {
        let b = book().lock().unwrap();
        (b.can.get(sn).copied(), b.asked.contains(sn), b.busy.contains(sn))
    };
    if can.is_none() && !asked { ask_once(ui.ctx(), m, sn); }
    if can != Some(true) { return false; }
    let active = active_snooze(sn);
    let r = Rect::from_center_size(center, Vec2::splat(26.0));
    let resp = click(ui, r, Id::unique(("snooze-bell", sn))).on_hover_text(active.as_ref().map(until_text).unwrap_or_else(|| "Snooze notifications".into()));
    if resp.hovered() { ui.painter().rect_filled(r, 13, white(0x10)); }
    if busy {
        spinner(ui, center, 6.0, ACCENT, 2.0);
    } else if active.is_some() {
        icons::paint_at(ui.painter(), Icon::Bell, center, 15.0, WARN);
        ui.painter().line_segment([center + Vec2::new(-7.0, -7.0), center + Vec2::new(7.0, 7.0)], egui::Stroke::new(1.8, WARN));
    } else {
        icons::paint_at(ui.painter(), Icon::Bell, center, 15.0, MUTED);
    }
    let pass = ui.ctx().cumulative_pass_nr();
    if resp.clicked() && !busy {
        book().lock().unwrap().menu = Some((sn.to_string(), pass));
    }
    let menu = book().lock().unwrap().menu.clone();
    if let Some((msn, opened)) = menu {
        if msn == sn {
            let mut pick = None;
            let (_, close) = popup(ui, Id::unique(("snooze-menu", sn)), r.center_bottom() + Vec2::new(0.0, 4.0), Align2::CENTER_TOP, 200.0, opened, |ui| {
                if let Some(s) = &active {
                    para(ui, &until_text(s), 13.0, TEXT);
                    ui.add_space(4.0);
                    if menu_item(ui, "Cancel snooze", false, Id::unique(("snooze-cancel", sn))) { pick = Some(0); }
                } else {
                    para(ui, "Snooze notifications for", 12.5, MUTED);
                    ui.add_space(4.0);
                    for (mins, label) in SNOOZE_CHOICES {
                        if menu_item(ui, label, false, Id::unique(("snooze-pick", sn, mins))) { pick = Some(mins); }
                    }
                }
            });
            if let Some(mins) = pick { start_snooze(ui.ctx(), &m.backend, sn, mins); }
            if pick.is_some() || close { book().lock().unwrap().menu = None; }
        }
    }
    true
}

// ---- the camera page's sections ----------------------------------------------------------------------------

/// The zone row's line: "Whole picture" with no zones, else how many; the S4 counts its wide lens and adds the PTZ
/// positions that have zones.
fn zones_summary(z: &ActivityZones) -> String {
    let n = z.list(ZoneLens::Wide, None).zones.len();
    let mut s = match n { 0 => "Whole picture".to_string(), 1 => "1 zone".to_string(), n => format!("{n} zones") };
    let positions = z.lists.iter().filter(|l| l.lens == ZoneLens::Ptz && !l.zones.is_empty()).count();
    if z.per_position && positions > 0 {
        s += &format!(" · PTZ: {positions} position{}", if positions == 1 { "" } else { "s" });
    }
    s
}

enum Msg {
    Loaded(Result<Option<CameraSettings>, String>),
    /// The camera's activity zones (None: not offered, or not read).
    Zones(Option<ActivityZones>),
    Wrote { key: String, value: i64, err: Option<String> },
    SignalFirst(i64),
    Signal(Result<i64, String>),
}

#[derive(Default)]
struct Signal { running: bool, first: Option<i64>, result: Option<i64>, error: Option<String> }

pub struct DeviceSettingsUi {
    sn: String,
    backend: Arc<Backend>,
    tx: Tx<Msg>,
    rx: std::sync::mpsc::Receiver<Msg>,
    data: Option<CameraSettings>,
    zones: Option<ActivityZones>,
    loading: bool,
    error: Option<String>,
    /// key → the value shown while its write is in flight.
    pending: HashMap<String, i64>,
    /// key → why its last change failed.
    failed: HashMap<String, String>,
    /// The choice whose picker is open, and the frame it opened on.
    choice_open: Option<(String, u64)>,
    snooze_open: Option<u64>,
    signal: Signal,
}

impl DeviceSettingsUi {
    pub fn new(m: &Model, sn: &str) -> DeviceSettingsUi {
        let (tx, rx) = rt::channel(&m.ctx);
        let mut s = DeviceSettingsUi {
            sn: sn.into(), backend: m.backend.clone(), tx, rx, data: None, zones: None, loading: false, error: None, pending: HashMap::new(),
            failed: HashMap::new(), choice_open: None, snooze_open: None, signal: Signal::default(),
        };
        s.load(false);
        s
    }

    /// Read the settings, then the activity zones from the same table; `fresh` asks the HomeBase for its table again
    /// (the page's Refresh / F5).
    pub fn load(&mut self, fresh: bool) {
        self.loading = true;
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            tx.send(Msg::Loaded(b.camera_settings(&sn, fresh).await.map_err(|e| e.to_string())));
            tx.send(Msg::Zones(b.activity_zones(&sn, false).await.ok().flatten()));
        });
    }

    /// Read the activity zones again from the held table (back from the zone editor, which may have saved).
    pub fn reload_zones(&mut self) {
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move { tx.send(Msg::Zones(b.activity_zones(&sn, false).await.ok().flatten())); });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Loaded(r) => {
                    self.loading = false;
                    match r {
                        Ok(d) => {
                            if let Some(d) = &d {
                                let tx = snooze_tx(ctx);
                                tx.send(SnoozeMsg::Known { sn: self.sn.clone(), can: d.can_snooze, snooze: d.snooze });
                                // (The home card's motion switch and badge follow the page.)
                                if let Some(v) = d.settings.iter().find(|x| x.key == "motionDetection").and_then(|x| x.value) {
                                    tx.send(SnoozeMsg::Motion { sn: self.sn.clone(), on: v != 0 });
                                }
                            }
                            self.data = d;
                            self.error = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Wrote { key, value, err } => {
                    self.pending.remove(&key);
                    match err {
                        None => {
                            if key == "motionDetection" {
                                let mut b = book().lock().unwrap();
                                if !b.motion_busy.contains(&self.sn) { b.motion.insert(self.sn.clone(), value != 0); }
                            }
                            if let Some(d) = &mut self.data {
                                for s in d.settings.iter_mut().filter(|s| s.key == key) { s.value = Some(value); }
                            }
                        }
                        Some(e) => { self.failed.insert(key, e); }
                    }
                }
                Msg::Zones(z) => self.zones = z,
                Msg::SignalFirst(v) => self.signal.first = Some(v),
                Msg::Signal(r) => {
                    self.signal.running = false;
                    match r { Ok(v) => self.signal.result = Some(v), Err(e) => self.signal.error = Some(e) }
                }
            }
        }
        poll_snoozes();
    }

    fn shown(&self, s: &CameraSetting) -> Option<i64> { self.pending.get(s.key).copied().or(s.value) }

    /// Only ever from the user's click on the page.
    fn change(&mut self, s: &CameraSetting, value: i64) {
        if self.pending.contains_key(s.key) || Some(value) == self.shown(s) { return; }
        self.pending.insert(s.key.to_string(), value);
        self.failed.remove(s.key);
        let (b, sn, tx, key) = (self.backend.clone(), self.sn.clone(), self.tx.clone(), s.key.to_string());
        rt::spawn(async move {
            let err = b.set_camera_setting(&sn, &key, value).await.err().map(|e| e.to_string());
            tx.send(Msg::Wrote { key, value, err });
        });
    }

    /// The settings sections; returns true when the activity zones row was clicked (the page opens the editor).
    pub fn show(&mut self, ui: &mut Ui, m: &Model) -> bool {
        self.poll(ui.ctx());
        if !self.pending.is_empty() || self.signal.running || book().lock().unwrap().busy.contains(&self.sn) {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        let Some(d) = self.data.clone() else {
            if self.loading {
                section_icon(ui, Some(Icon::Settings), "Settings", |ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
                    spinner(ui, Pos2::new(r.left() + 22.0, r.center().y), 7.0, ACCENT, 2.0);
                    text(ui, Pos2::new(r.left() + 38.0, r.center().y), Align2::LEFT_CENTER, "Reading the camera's settings from the HomeBase…", font(13.0), MUTED);
                });
            } else if let Some(e) = self.error.clone() {
                section_icon(ui, Some(Icon::Settings), "Settings", |ui| { pad(ui, |ui| para(ui, &format!("Couldn't read the settings: {e}"), 13.0, BAD)); });
            }
            return false;
        };
        let mut open_zones = false;
        for g in GROUPS {
            let items: Vec<CameraSetting> = d.settings.iter().filter(|s| s.group == g).cloned().collect();
            let snooze = g == "Notifications" && d.can_snooze;
            let zones = if g == "Detection" { self.zones.as_ref().map(zones_summary) } else { None };
            if items.is_empty() && !snooze && zones.is_none() { continue; }
            section_icon(ui, group_icon(g), g, |ui| {
                if snooze { self.snooze_row(ui, m); }
                for (i, s) in items.iter().enumerate() {
                    if i > 0 || snooze { row_divider(ui); }
                    self.setting_row(ui, s);
                }
                if let Some(sub) = &zones {
                    if !items.is_empty() { row_divider(ui); }
                    open_zones = self.zones_row(ui, sub);
                }
            });
        }
        if d.signal_test {
            section_icon(ui, Some(Icon::Wifi), "Wi-Fi", |ui| self.signal_row(ui));
        }
        ui.add_space(10.0);
        para(ui, &format!("{} A change is sent to the camera through the HomeBase and kept in eufy's cloud too.",
            if d.from_station { "Values from the HomeBase." } else { "Values from eufy's cloud copy (the HomeBase's own table hasn't arrived)." }), 12.0, MUTED);
        open_zones
    }

    /// "Activity zones" with the summary under it and a chevron; the whole row opens the editor.
    fn zones_row(&self, ui: &mut Ui, sub: &str) -> bool {
        let r = Self::label_row(ui, Some((Icon::Zone, MUTED)), "Activity zones", Some(sub), 0.0);
        let resp = click(ui, r, Id::unique(("zones-row", &self.sn)));
        if resp.hovered() { ui.painter().rect_filled(r.shrink(1.0), 14, white(0x08)); }
        icons::paint_at(ui.painter(), Icon::Right, Pos2::new(r.right() - 22.0, r.center().y), 18.0, MUTED);
        resp.clicked()
    }

    /// A label (and a line under it) on the left, `h` tall, after its 18 px icon in `tint` (the info rows' column);
    /// returns the row and where the right-hand control goes.
    fn label_row(ui: &mut Ui, icon: Option<(Icon, Color32)>, label: &str, sub: Option<&str>, indent: f32) -> Rect {
        let h = if sub.is_some() { 52.0 } else { 42.0 };
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
        if let Some((i, tint)) = icon {
            icons::paint_at(ui.painter(), i, Pos2::new(r.left() + 23.0 + indent, r.center().y), 18.0, tint);
        }
        let x = r.left() + 14.0 + indent + if icon.is_some() { 28.0 } else { 0.0 };
        if let Some(sub) = sub {
            text_clipped(ui, Pos2::new(x, r.top() + 17.0), Align2::LEFT_CENTER, label, font(14.5), TEXT, r.right() - x - 136.0);
            text_clipped(ui, Pos2::new(x, r.top() + 36.0), Align2::LEFT_CENTER, sub, font(12.0), MUTED, r.right() - x - 136.0);
        } else {
            text_clipped(ui, Pos2::new(x, r.center().y), Align2::LEFT_CENTER, label, font(14.5), TEXT, r.right() - x - 136.0);
        }
        r
    }

    fn switch_at(ui: &mut Ui, r: Rect, on: bool, busy: bool, id: Id) -> bool {
        let sr = Rect::from_center_size(Pos2::new(r.right() - 40.0, r.center().y), Vec2::new(52.0, 30.0));
        if busy {
            spinner(ui, sr.center(), 7.0, ACCENT, 2.0);
            false
        } else {
            switch(ui, sr, on, id)
        }
    }

    fn setting_row(&mut self, ui: &mut Ui, s: &CameraSetting) {
        let busy = self.pending.contains_key(s.key);
        let v = self.shown(s);
        let icon = setting_icon(s.key);
        match s.kind {
            SettingKind::Switch => {
                let r = Self::label_row(ui, Some((icon, if v.unwrap_or(0) != 0 { ACCENT } else { MUTED })), s.label, s.help, 0.0);
                if v.is_some() && Self::switch_at(ui, r, v.unwrap_or(0) != 0, busy, Id::unique(("set-sw", &self.sn, s.key))) {
                    self.change(s, if v.unwrap_or(0) != 0 { 0 } else { 1 });
                } else if v.is_none() {
                    text(ui, Pos2::new(r.right() - 16.0, r.center().y), Align2::RIGHT_CENTER, "Unknown", font(13.0), MUTED);
                }
            }
            SettingKind::Choice => {
                let r = Self::label_row(ui, Some((icon, MUTED)), s.label, s.help, 0.0);
                let current = s.options.iter().find(|o| Some(o.value) == v).map(|o| o.label.to_string()).or(v.map(|x| x.to_string())).unwrap_or_else(|| "Unknown".into());
                let tw = text_width(ui, &current, bold(13.5));
                let br = Rect::from_min_max(Pos2::new(r.right() - tw - 46.0, r.center().y - 15.0), Pos2::new(r.right() - 10.0, r.center().y + 15.0));
                let id = Id::unique(("set-choice", &self.sn, s.key));
                if busy {
                    spinner(ui, Pos2::new(r.right() - 40.0, r.center().y), 7.0, ACCENT, 2.0);
                } else {
                    let resp = click(ui, br, id);
                    ui.painter().rect_filled(br, 9, if resp.hovered() { PANEL2 } else { Color32::TRANSPARENT });
                    text(ui, Pos2::new(br.right() - 28.0, br.center().y), Align2::RIGHT_CENTER, &current, bold(13.5), ACCENT);
                    icons::paint_at(ui.painter(), Icon::Down, Pos2::new(br.right() - 14.0, br.center().y), 14.0, MUTED);
                    if resp.clicked() { self.choice_open = Some((s.key.to_string(), ui.ctx().cumulative_pass_nr())); }
                }
                if let Some((k, opened)) = self.choice_open.clone() {
                    if k == s.key {
                        let mut pick = None;
                        let (_, close) = popup(ui, id.with("menu"), br.right_bottom() + Vec2::new(0.0, 4.0), Align2::RIGHT_TOP, 200.0, opened, |ui| {
                            for o in s.options.iter() {
                                if menu_item(ui, o.label, Some(o.value) == v, id.with(o.value)) { pick = Some(o.value); }
                            }
                        });
                        if let Some(p) = pick { self.change(s, p); }
                        if pick.is_some() || close { self.choice_open = None; }
                    }
                }
            }
            SettingKind::Flags => {
                let r = Self::label_row(ui, Some((icon, MUTED)), s.label, s.help, 0.0);
                if busy { spinner(ui, Pos2::new(r.right() - 40.0, r.center().y), 7.0, ACCENT, 2.0); }
                for o in s.options.iter() {
                    let on = v.map(|x| x & o.value == o.value).unwrap_or(false);
                    let rr = Self::label_row(ui, Some(flag_icon(s.key, o.value).map(|i| (i, if on { ACCENT } else { MUTED })).unwrap_or((Icon::Motion, Color32::TRANSPARENT))), o.label, None, 16.0);
                    if v.is_some() && !busy && switch(ui, Rect::from_center_size(Pos2::new(rr.right() - 40.0, rr.center().y), Vec2::new(52.0, 30.0)), on, Id::unique(("set-flag", &self.sn, s.key, o.value))) {
                        let cur = v.unwrap_or(0);
                        self.change(s, if on { cur & !o.value } else { cur | o.value });
                    }
                }
            }
        }
        if let Some(e) = self.failed.get(s.key).cloned() {
            pad(ui, |ui| para(ui, &format!("Not changed: {e}"), 12.5, BAD));
        }
    }

    fn snooze_row(&mut self, ui: &mut Ui, m: &Model) {
        let active = active_snooze(&self.sn);
        let (busy, err) = { let b = book().lock().unwrap(); (b.busy.contains(&self.sn), b.errors.get(&self.sn).cloned()) };
        let sub = active.as_ref().map(until_text).unwrap_or_else(|| "Pause this camera's notifications for a while".into());
        let r = Self::label_row(ui, Some((Icon::BellOff, MUTED)), "Snooze notifications", Some(&sub), 0.0);
        let label = if active.is_some() { "Cancel snooze" } else { "Snooze…" };
        let tw = text_width(ui, label, bold(13.5));
        let br = Rect::from_min_max(Pos2::new(r.right() - tw - 34.0, r.center().y - 15.0), Pos2::new(r.right() - 10.0, r.center().y + 15.0));
        if busy {
            spinner(ui, Pos2::new(r.right() - 40.0, r.center().y), 7.0, ACCENT, 2.0);
        } else {
            let resp = click(ui, br, Id::unique(("snooze-btn", &self.sn)));
            ui.painter().rect_filled(br, 9, if resp.hovered() { alpha(ACCENT, 0.18) } else { Color32::TRANSPARENT });
            text(ui, br.center(), Align2::CENTER_CENTER, label, bold(13.5), ACCENT);
            if resp.clicked() {
                if active.is_some() { start_snooze(ui.ctx(), &m.backend, &self.sn, 0); } else { self.snooze_open = Some(ui.ctx().cumulative_pass_nr()); }
            }
        }
        if let Some(opened) = self.snooze_open {
            let mut pick = None;
            let (_, close) = popup(ui, Id::unique(("snooze-pick-menu", &self.sn)), br.right_bottom() + Vec2::new(0.0, 4.0), Align2::RIGHT_TOP, 200.0, opened, |ui| {
                para(ui, "Snooze notifications for", 12.5, MUTED);
                ui.add_space(4.0);
                for (mins, label) in SNOOZE_CHOICES {
                    if menu_item(ui, label, false, Id::unique(("snooze-page-pick", mins))) { pick = Some(mins); }
                }
            });
            if let Some(mins) = pick { start_snooze(ui.ctx(), &m.backend, &self.sn, mins); }
            if pick.is_some() || close { self.snooze_open = None; }
        }
        if let Some(e) = err {
            pad(ui, |ui| para(ui, &format!("Snooze not changed: {e}"), 12.5, BAD));
        }
    }

    fn signal_row(&mut self, ui: &mut Ui) {
        let q = |r: i64| if r >= -50 { "excellent" } else if r >= -60 { "good" } else if r >= -70 { "fair" } else { "weak" };
        let sub = if self.signal.running {
            format!("Measuring… (about 11 s){}", self.signal.first.map(|v| format!(", first reading {v} dBm")).unwrap_or_default())
        } else if let Some(v) = self.signal.result {
            format!("{v} dBm ({}), measured just now", q(v))
        } else {
            "Measures the camera's Wi-Fi signal (changes nothing)".into()
        };
        let r = Self::label_row(ui, Some((Icon::Wifi, MUTED)), "Signal test", Some(&sub), 0.0);
        let label = if self.signal.result.is_some() { "Test again" } else { "Test" };
        let tw = text_width(ui, label, bold(13.5));
        let br = Rect::from_min_max(Pos2::new(r.right() - tw - 34.0, r.center().y - 15.0), Pos2::new(r.right() - 10.0, r.center().y + 15.0));
        if self.signal.running {
            spinner(ui, Pos2::new(r.right() - 40.0, r.center().y), 7.0, ACCENT, 2.0);
        } else {
            let resp = click(ui, br, Id::unique(("signal-btn", &self.sn)));
            ui.painter().rect_filled(br, 9, if resp.hovered() { alpha(ACCENT, 0.18) } else { Color32::TRANSPARENT });
            text(ui, br.center(), Align2::CENTER_CENTER, label, bold(13.5), ACCENT);
            if resp.clicked() {
                self.signal = Signal { running: true, ..Signal::default() };
                let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
                let tx1 = tx.clone();
                rt::spawn(async move {
                    let r = b.wifi_signal_test(&sn, move |v| tx1.send(Msg::SignalFirst(v))).await.map_err(|e| e.to_string());
                    tx.send(Msg::Signal(r));
                });
            }
        }
        if let Some(e) = self.signal.error.clone() {
            pad(ui, |ui| para(ui, &format!("The test didn't finish: {e}"), 12.5, BAD));
        }
    }
}

/// Body text inside a card, inset like the rows.
fn pad(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(egui::Margin { left: 14, right: 14, top: 0, bottom: 10 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui)
    });
}
