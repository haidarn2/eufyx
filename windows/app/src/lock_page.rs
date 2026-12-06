//! A smart lock's page: locked or unlocked (the cloud's param 6000), battery, Lock and Unlock, and the auto-lock
//! setting. Lock asks first; Unlock asks first and must be pressed and held. Auto-lock is read from the lock itself on
//! request (it wakes the lock), and a change asks first. After an action the state is read again from the cloud.

use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Ui, Vec2};
use eufy_core::{AutoLock, Device, LockOutcome};

use crate::app::Nav;
use crate::dialog::{self, Answer};
use crate::homebase::page_column;
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::rt::{self, Tx};
use crate::theme::*;
use crate::widgets::*;

/// The delays offered for auto-lock (seconds).
const DELAYS: [i32; 8] = [10, 30, 60, 90, 120, 180, 300, 600];

enum LMsg {
    Action { lock: bool, res: Result<LockOutcome, String> },
    Auto(Result<AutoLock, String>),
    AutoSaved(Result<LockOutcome, String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Lock,
    Unlock,
    AutoLock,
}

pub struct LockUi {
    sn: String,
    tx: Tx<LMsg>,
    rx: std::sync::mpsc::Receiver<LMsg>,
    busy: Option<bool>,
    ask: Option<Ask>,
    note: Option<(String, Color32)>,
    /// What the lock was asked to become, until the cloud says so (or a while passes).
    expecting: Option<(bool, Instant)>,
    refresh_at: Vec<Instant>,
    auto: Option<AutoLock>,
    auto_loading: bool,
    auto_error: Option<String>,
    auto_saving: bool,
    edit_on: bool,
    edit_delay: i32,
}

/// A paragraph inside a section card, inset like its rows.
fn inset_para(ui: &mut Ui, s: &str, color: Color32) {
    let r = Rect::from_min_size(ui.cursor().min + Vec2::new(14.0, 0.0), Vec2::new(ui.available_width() - 28.0, 1000.0));
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
    para(&mut c, s, 13.0, color);
    let h = c.min_rect().height();
    ui.allocate_space(Vec2::new(ui.available_width(), h + 6.0));
}

fn delay_text(s: i32) -> String {
    if s < 60 { format!("{s} s") } else if s % 60 == 0 { format!("{} min", s / 60) } else { format!("{}:{:02} min", s / 60, s % 60) }
}

impl LockUi {
    pub fn new(m: &Model, sn: &str) -> LockUi {
        let (tx, rx) = rt::channel(&m.ctx);
        LockUi {
            sn: sn.into(), tx, rx, busy: None, ask: None, note: None, expecting: None, refresh_at: vec![], auto: None, auto_loading: false,
            auto_error: None, auto_saving: false, edit_on: false, edit_delay: 30,
        }
    }

    pub fn consumed_escape(&self) -> bool { self.ask.is_some() }

    fn read_auto(&mut self, m: &Model) {
        self.auto_loading = true;
        self.auto_error = None;
        let (b, tx, sn) = (m.backend.clone(), self.tx.clone(), self.sn.clone());
        rt::spawn(async move { tx.send(LMsg::Auto(b.auto_lock(&sn).await.map_err(|e| e.to_string()))) });
    }

    fn act(&mut self, m: &Model, lock: bool) {
        self.busy = Some(lock);
        self.note = None;
        let (b, tx, sn) = (m.backend.clone(), self.tx.clone(), self.sn.clone());
        rt::spawn(async move { tx.send(LMsg::Action { lock, res: b.lock_door(&sn, lock).await.map_err(|e| e.to_string()) }) });
    }

    fn save_auto(&mut self, m: &Model) {
        self.auto_saving = true;
        self.note = None;
        let (b, tx, sn, on, d) = (m.backend.clone(), self.tx.clone(), self.sn.clone(), self.edit_on, self.edit_delay);
        rt::spawn(async move { tx.send(LMsg::AutoSaved(b.set_auto_lock(&sn, on, d).await.map_err(|e| e.to_string()))) });
    }

    fn poll(&mut self, m: &mut Model) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                LMsg::Action { lock, res } => {
                    self.busy = None;
                    let verb = if lock { "Locked" } else { "Unlocked" };
                    self.note = Some(match res {
                        Ok(LockOutcome::Done) => (format!("{verb}: the lock confirmed it"), OK),
                        Ok(LockOutcome::Refused(c)) => (format!("The lock refused ({c})"), BAD),
                        Ok(LockOutcome::NoAnswer) => ("Sent; the lock didn't confirm. Its state will update shortly.".into(), WARN),
                        Err(e) => (format!("Couldn't reach the lock: {e}"), BAD),
                    });
                    if matches!(self.note.as_ref().map(|n| n.1), Some(c) if c != BAD) {
                        self.expecting = Some((lock, Instant::now()));
                    }
                    let now = Instant::now();
                    self.refresh_at = vec![now + Duration::from_secs(3), now + Duration::from_secs(10), now + Duration::from_secs(25)];
                }
                LMsg::Auto(r) => {
                    self.auto_loading = false;
                    match r {
                        Ok(a) => {
                            self.edit_on = a.enabled;
                            self.edit_delay = a.delay_seconds;
                            self.auto = Some(a);
                        }
                        Err(e) => self.auto_error = Some(e),
                    }
                }
                LMsg::AutoSaved(r) => {
                    self.auto_saving = false;
                    self.note = Some(match r {
                        Ok(LockOutcome::Done) => ("Auto-lock changed".into(), OK),
                        Ok(LockOutcome::Refused(c)) => (format!("The lock refused the change ({c})"), BAD),
                        Ok(LockOutcome::NoAnswer) => ("Sent; the lock didn't confirm".into(), WARN),
                        Err(e) => (format!("Couldn't change auto-lock: {e}"), BAD),
                    });
                    if !matches!(self.note.as_ref().map(|n| n.1), Some(c) if c == BAD) {
                        self.read_auto(m);
                    }
                }
            }
        }
        if let Some(at) = self.refresh_at.first().copied() {
            if Instant::now() >= at {
                self.refresh_at.remove(0);
                m.refresh(true);
            }
            m.ctx.request_repaint_after(at.saturating_duration_since(Instant::now()).max(Duration::from_millis(100)));
        }
    }

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model, f5: bool) -> Option<Nav> {
        self.poll(m);
        let device: Option<Device> = m.device(&self.sn).cloned();
        let name = device.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "Lock".into());
        let cloud_state = device.as_ref().and_then(|d| d.lock_state());
        if let (Some((want, at)), Some(now)) = (self.expecting, cloud_state) {
            if now == want || at.elapsed() > Duration::from_secs(40) {
                self.expecting = None;
            }
        }
        let (back, refresh) = page_header(ui, "Smart lock", true, true);
        if refresh || f5 {
            m.refresh(true);
        }
        let mut nav = back.then_some(Nav::Back);
        page_column(ui, "lock-scroll", |ui| {
            // The state.
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 150.0), Sense::hover());
            ui.painter().rect_filled(r, 16, PANEL);
            let (icon, label, colour) = match cloud_state {
                Some(true) => (Icon::Lock, "Locked", OK),
                Some(false) => (Icon::Unlock, "Unlocked", WARN),
                None => (Icon::Lock, "State unknown", MUTED),
            };
            let c = Pos2::new(r.left() + 62.0, r.center().y);
            ui.painter().circle_filled(c, 38.0, alpha(colour, 0.16));
            icons::paint_at(ui.painter(), icon, c, 36.0, colour);
            let x = r.left() + 120.0;
            text_clipped(ui, Pos2::new(x, r.center().y - 28.0), Align2::LEFT_CENTER, &name, bold(20.0), TEXT, r.right() - x - 16.0);
            text(ui, Pos2::new(x, r.center().y + 2.0), Align2::LEFT_CENTER, label, bold(16.0), colour);
            let mut parts = vec![];
            if let Some(d) = &device {
                parts.push(d.model.clone());
                if let Some(b) = d.battery() {
                    parts.push(format!("battery {b}%"));
                }
            }
            if let Some((want, _)) = self.expecting {
                if cloud_state != Some(want) {
                    parts.push(format!("waiting for the cloud to show it {}", if want { "locked" } else { "unlocked" }));
                }
            }
            text_clipped(ui, Pos2::new(x, r.center().y + 28.0), Align2::LEFT_CENTER, &parts.join(" · "), font(13.0), MUTED, r.right() - x - 16.0);

            // Lock / Unlock.
            ui.add_space(14.0);
            let (br, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
            let bw = (br.width() - 12.0) / 2.0;
            let lock_r = Rect::from_min_size(br.min, Vec2::new(bw, 52.0));
            let unlock_r = Rect::from_min_size(Pos2::new(br.left() + bw + 12.0, br.top()), Vec2::new(bw, 52.0));
            let idle = self.busy.is_none() && !self.auto_saving;
            for (rect, lock, title, ic) in [(lock_r, true, "Lock", Icon::Lock), (unlock_r, false, "Unlock", Icon::Unlock)] {
                let resp = click_enabled(ui, rect, Id::unique(("lock-btn", lock)), idle);
                let base = if lock { ACCENT } else { Color32::from_rgb(0x2A, 0x2F, 0x3A) };
                ui.painter().rect_filled(rect, 14, if !idle { alpha(base, 0.4) } else if resp.hovered() { alpha(base, 0.85) } else { base });
                if self.busy == Some(lock) {
                    spinner(ui, Pos2::new(rect.center().x - 46.0, rect.center().y), 8.0, Color32::WHITE, 2.0);
                    text(ui, rect.center() + Vec2::new(8.0, 0.0), Align2::CENTER_CENTER, if lock { "Locking…" } else { "Unlocking…" }, bold(15.0), Color32::WHITE);
                } else {
                    icons::paint_at(ui.painter(), ic, Pos2::new(rect.center().x - 34.0, rect.center().y), 20.0, Color32::WHITE);
                    text(ui, rect.center() + Vec2::new(8.0, 0.0), Align2::CENTER_CENTER, title, bold(15.0), Color32::WHITE);
                }
                if resp.clicked() {
                    self.ask = Some(if lock { Ask::Lock } else { Ask::Unlock });
                }
            }
            if let Some((s, c)) = &self.note {
                ui.add_space(10.0);
                para(ui, s, 13.0, *c);
            }

            // Auto-lock.
            section(ui, "Auto-lock", |ui| {
                ui.add_space(8.0);
                match (&self.auto, self.auto_loading) {
                    (_, true) => {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                        spinner(ui, Pos2::new(r.left() + 26.0, r.center().y), 8.0, MUTED, 2.0);
                        text(ui, Pos2::new(r.left() + 44.0, r.center().y), Align2::LEFT_CENTER, "Asking the lock…", font(14.0), MUTED);
                    }
                    (None, false) => {
                        if let Some(e) = &self.auto_error {
                            inset_para(ui, &format!("Couldn't read it: {e}"), BAD);
                        } else {
                            inset_para(ui, "Read from the lock itself (this wakes it for a few seconds).", MUTED);
                        }
                        if secondary_button(ui, "Read auto-lock", true, Id::unique("lock-auto-read")) {
                            self.read_auto(m);
                        }
                    }
                    (Some(a), false) => {
                        let a = a.clone();
                        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
                        text(ui, Pos2::new(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, "Lock automatically", font(14.0), TEXT);
                        let sw = Rect::from_center_size(Pos2::new(r.right() - 34.0, r.center().y), Vec2::new(44.0, 26.0));
                        if switch(ui, sw, self.edit_on, Id::unique("lock-auto-on")) && !self.auto_saving {
                            self.edit_on = !self.edit_on;
                        }
                        ui.add_space(4.0);
                        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                        text(ui, Pos2::new(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, "After", font(13.0), MUTED);
                        let mut choices: Vec<i32> = DELAYS.to_vec();
                        if !choices.contains(&self.edit_delay) {
                            choices.push(self.edit_delay);
                            choices.sort();
                        }
                        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(ui.cursor().min + Vec2::new(14.0, 0.0), Vec2::new(ui.available_width() - 28.0, 40.0))).layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true)));
                        row.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        for d in choices {
                            if small_chip(&mut row, &delay_text(d), self.edit_delay == d, Id::unique(("lock-delay", d))) && !self.auto_saving {
                                self.edit_delay = d;
                            }
                        }
                        let h = row.min_rect().height();
                        ui.allocate_space(Vec2::new(ui.available_width(), h + 8.0));
                        if a.schedule {
                            inset_para(ui, "Auto-lock runs on a schedule set in the eufy app (kept as it is).", MUTED);
                        }
                        let changed = self.edit_on != a.enabled || self.edit_delay != a.delay_seconds;
                        ui.add_space(4.0);
                        if self.auto_saving {
                            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                            spinner(ui, Pos2::new(r.left() + 26.0, r.center().y), 8.0, MUTED, 2.0);
                            text(ui, Pos2::new(r.left() + 44.0, r.center().y), Align2::LEFT_CENTER, "Saving…", font(14.0), MUTED);
                        } else if secondary_button(ui, if changed { "Save auto-lock" } else { "Read again" }, idle, Id::unique("lock-auto-save")) {
                            if changed {
                                self.ask = Some(Ask::AutoLock);
                            } else {
                                self.read_auto(m);
                            }
                        }
                    }
                }
                ui.add_space(6.0);
            });
            ui.add_space(10.0);
            para(ui, "The state comes from eufy's cloud (the lock reports it there); after an action it's read again a few times.", 12.0, MUTED);
        });

        // The confirms.
        if let Some(a) = self.ask {
            let (title, body, action, danger, hold) = match a {
                Ask::Lock => (format!("Lock {name}?"), "The lock will turn its bolt now.".to_string(), "Lock", false, false),
                Ask::Unlock => (format!("Unlock {name}?"), "Anyone at the door can open it once it's unlocked. Press and hold to unlock.".to_string(), "Unlock", true, true),
                Ask::AutoLock => (
                    format!("Change auto-lock on {name}?"),
                    if self.edit_on { format!("Lock automatically {} after it's unlocked.", delay_text(self.edit_delay)) } else { "Turn auto-lock off: the door stays unlocked until someone locks it.".into() },
                    "Save",
                    !self.edit_on,
                    false,
                ),
            };
            match dialog::confirm(ui, Id::unique(("lock-confirm", &self.sn)), &title, &body, action, danger, hold) {
                Answer::Open => {}
                Answer::Cancel => self.ask = None,
                Answer::Confirm => {
                    self.ask = None;
                    match a {
                        Ask::Lock => self.act(m, true),
                        Ask::Unlock => self.act(m, false),
                        Ask::AutoLock => self.save_auto(m),
                    }
                }
            }
        }
        if nav.is_some() && self.busy.is_some() {
            // Leaving while it runs is fine: the action finishes on its own.
            nav = Some(Nav::Back);
        }
        nav
    }
}
