//! Signing in to eufy (Android's SignInScreen.kt): email, password and country, then a captcha or a one-time code if
//! eufy asks. The password lives only in this screen's memory (and the core's, until the login finishes): it's never
//! logged or saved. Only the country is remembered.

use egui::{Align2, Color32, Id, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2};
use eufy_core::AuthState;

use crate::countries;
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::theme::*;
use crate::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Splash,
    Credentials,
    Captcha,
    Code,
}

pub struct SignIn {
    step: Step,
    email: String,
    password: String,
    answer: String,
    code: String,
    show_password: bool,
    email_invalid: bool,
    country: String,
    country_source: Option<&'static str>,
    /// The guess from this connection's IP, asked at start (only when no country was used before), until it answers.
    ip_guess: Option<std::sync::mpsc::Receiver<Option<String>>>,
    /// Chosen in the picker: no guess replaces it.
    picked: bool,
    picker: Option<(u64, String)>,
    captcha: Option<(bool, Option<TextureHandle>)>,
    code_method: Option<String>,
    focus_next: Option<&'static str>,
}

struct Failure {
    title: String,
    detail: Option<String>,
}

/// A readable message for a failed step; eufy's own words (if any) underneath.
fn friendly_error(raw: &str, step: Step) -> Failure {
    let m = raw.to_lowercase();
    let eufy = raw.split_once("): ").map(|x| x.1.trim().to_string()).filter(|s| !s.is_empty() && s.to_lowercase() != "null");
    let any = |ws: &[&str]| ws.iter().any(|w| m.contains(w));
    let f = |t: &str, d: Option<String>| Failure { title: t.into(), detail: d };
    if any(&["dns", "resolve", "failed to connect", "timeout", "timed out", "unreachable", "connection reset", "connection abort", "error sending request"]) {
        f("Couldn't reach eufy. Check the internet connection and try again.", None)
    } else if any(&["too many", "frequent", "too often", "try again later", "locked"]) {
        f("eufy is refusing sign-ins for now after too many attempts. Wait a few minutes and try again.", eufy)
    } else if step == Step::Code {
        f("That code didn't work. Check it and try again, or start over to get a new one.", eufy)
    } else if step == Step::Captcha {
        f("The captcha couldn't be checked. Try again, or start over.", eufy.or(Some(raw.into())))
    } else if any(&["not exist", "not registered", "no account", "not found"]) {
        f("No eufy account was found for that email in this region. Check the email, and that the country is the one the account was registered in.", eufy)
    } else if any(&["password", "incorrect", "wrong", "invalid"]) {
        f("The email or password isn't right.", eufy)
    } else {
        f("Sign-in didn't work.", eufy.or(Some(raw.into())))
    }
}

fn valid_email(e: &str) -> bool {
    let Some((a, d)) = e.split_once('@') else { return false };
    !a.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !e.contains(' ')
}

impl SignIn {
    pub fn new(m: &Model) -> SignIn {
        let saved = m.settings.sign_in_country().map(|c| c.to_uppercase()).filter(|c| countries::is_valid(c));
        let detected = countries::detected();
        // Tiers: the last one used, else (when it answers) this connection's country, else Windows' region setting.
        let ip_guess = saved.is_none().then(|| ask_ip_country(&m.ctx));
        let (country, source) = match (saved, detected) {
            (Some(s), _) => (s, Some("Last used")),
            (None, Some(d)) => (d, Some("Detected")),
            _ => ("US".to_string(), None),
        };
        SignIn { step: Step::Splash, email: String::new(), password: String::new(), answer: String::new(), code: String::new(), show_password: false, email_invalid: false, country, country_source: source, ip_guess, picked: false, picker: None, captcha: None, code_method: None, focus_next: Some("email") }
    }

    fn track(&mut self, ui: &Ui, st: &AuthState) {
        let prev = self.step;
        self.step = match st {
            AuthState::SignedOut => Step::Credentials,
            AuthState::NeedCaptcha { image, retry } => {
                let fresh = !matches!(&self.captcha, Some((r, _)) if *r == *retry) || prev != Step::Captcha;
                if fresh || self.captcha.is_none() {
                    let tex = crate::jpeg::decode_any(image).map(|img| ui.ctx().load_texture("captcha", img, egui::TextureOptions::LINEAR));
                    self.captcha = Some((*retry, tex));
                }
                Step::Captcha
            }
            AuthState::NeedCode { method } => {
                self.code_method = method.clone();
                Step::Code
            }
            AuthState::Failed(_) => if self.step == Step::Splash { Step::Credentials } else { self.step },
            AuthState::Working | AuthState::SignedIn { .. } => self.step,
        };
        if self.step != prev {
            // Past the email + password, the password isn't needed any more.
            if self.step == Step::Captcha || self.step == Step::Code {
                self.password.clear();
            }
            if self.step != Step::Code {
                self.code.clear();
            }
            self.focus_next = Some(match self.step { Step::Captcha => "answer", Step::Code => "code", _ => "email" });
        }
    }

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model, st: &AuthState) {
        self.guess_country(ui);
        self.track(ui, st);
        let working = matches!(st, AuthState::Working);
        let failure = if let AuthState::Failed(e) = st { Some(friendly_error(e, self.step)) } else { None };
        let full = ui.max_rect();
        if self.step == Step::Splash {
            let c = full.center();
            brand_mark(ui, Rect::from_center_size(c - Vec2::new(0.0, 50.0), Vec2::splat(60.0)));
            let w = text_width(ui, "eufyX", bold(26.0));
            wordmark(ui, Pos2::new(c.x - w / 2.0, c.y + 4.0), 26.0);
            spinner(ui, c + Vec2::new(0.0, 56.0), 13.0, MUTED, 2.0);
            return;
        }
        let wide = full.width() >= 700.0 && full.width() > full.height() * 1.15;
        egui::ScrollArea::vertical().id_salt("signin").auto_shrink(false).show(ui, |ui| {
            let card_w = 440.0f32.min(full.width() - 40.0);
            let est_h = match self.step { Step::Credentials => 470.0, Step::Captcha => 470.0, _ => 420.0 } + if failure.is_some() { 70.0 } else { 0.0 };
            if wide {
                let total_w = 920.0f32.min(full.width() - 40.0);
                let x0 = full.left() + (full.width() - total_w) / 2.0;
                let y0 = full.top() + ((full.height() - est_h) / 2.0).max(24.0);
                let left = Rect::from_min_size(Pos2::new(x0, y0), Vec2::new(total_w / 2.0 - 20.0, est_h));
                let mut lc = ui.new_child(egui::UiBuilder::new().max_rect(left));
                lc.add_space((est_h - 220.0) / 2.0);
                brand(&mut lc, false, Some("Your eufy cameras, live and recorded, without the eufy app."));
                lc.add_space(22.0);
                privacy(&mut lc);
                let right = Rect::from_min_size(Pos2::new(x0 + total_w - card_w, y0), Vec2::new(card_w, est_h + 200.0));
                let mut rc = ui.new_child(egui::UiBuilder::new().max_rect(right));
                self.card(&mut rc, m, working, failure.as_ref());
                ui.allocate_space(Vec2::new(full.width(), (y0 - full.top()) + rc.min_rect().height() + 24.0));
            } else {
                let x0 = full.left() + (full.width() - card_w) / 2.0;
                let y0 = full.top() + ((full.height() - est_h - 200.0) / 2.0).max(24.0);
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(Pos2::new(x0, y0), Vec2::new(card_w, 4000.0))));
                brand(&mut c, true, Some("Sign in with your eufy account"));
                c.add_space(24.0);
                self.card(&mut c, m, working, failure.as_ref());
                c.add_space(18.0);
                privacy(&mut c);
                ui.allocate_space(Vec2::new(full.width(), (y0 - full.top()) + c.min_rect().height() + 24.0));
            }
        });
        self.country_picker(ui);
    }

    fn card(&mut self, ui: &mut Ui, m: &mut Model, working: bool, failure: Option<&Failure>) {
        egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE)).corner_radius(18).inner_margin(egui::Margin { left: 20, right: 20, top: 22, bottom: 14 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            match self.step {
                Step::Captcha => self.captcha_step(ui, m, working, failure),
                Step::Code => self.code_step(ui, m, working, failure),
                _ => self.credentials_step(ui, m, working, failure),
            }
        });
    }

    fn field(&mut self, ui: &mut Ui, which: &'static str, icon: Option<Icon>, hint: &str, enabled: bool, password: bool, invalid: bool) -> egui::Response {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
        let id = Id::unique(("field", which));
        let has_focus = ui.memory(|mm| mm.has_focus(id.with("te")));
        ui.painter().rect_stroke(r, 12, Stroke::new(if has_focus { 2.0 } else { 1.0 }, if invalid { BAD } else if has_focus { ACCENT } else { Color32::from_rgb(0x2E, 0x34, 0x40) }), StrokeKind::Inside);
        let mut left = r.left() + 14.0;
        if let Some(ic) = icon {
            icons::paint_at(ui.painter(), ic, Pos2::new(left + 10.0, r.center().y), 20.0, MUTED);
            left += 32.0;
        }
        let right_pad = if password { 44.0 } else { 14.0 };
        let te_rect = Rect::from_min_max(Pos2::new(left, r.top() + 4.0), Pos2::new(r.right() - right_pad, r.bottom() - 4.0));
        let buf: &mut String = match which { "email" => &mut self.email, "password" => &mut self.password, "answer" => &mut self.answer, _ => &mut self.code };
        let code = which == "code";
        let mut te = egui::TextEdit::singleline(buf).id(id.with("te")).hint_text(hint).frame(egui::Frame::NONE).desired_width(te_rect.width()).align(egui::Align2::LEFT_CENTER);
        te = te.font(if code { egui::FontId::monospace(20.0) } else { font(15.0) });
        if code {
            te = te.char_limit(8).align(egui::Align2::CENTER_CENTER);
        }
        if password && !self.show_password {
            te = te.password(true);
        }
        let resp = ui.add_enabled_ui(enabled, |ui| ui.put(te_rect, te)).inner;
        if code {
            // Digits only.
            self.code.retain(|c| c.is_ascii_digit());
        }
        if password {
            let c = Pos2::new(r.right() - 24.0, r.center().y);
            let ic = if self.show_password { Icon::EyeOff } else { Icon::Eye };
            if icon_button(ui, c, 34.0, ic, 20.0, MUTED, id.with("eye"), true).on_hover_text(if self.show_password { "Hide password" } else { "Show password" }).clicked() {
                self.show_password = !self.show_password;
            }
        }
        if self.focus_next == Some(which) {
            self.focus_next = None;
            ui.memory_mut(|mm| mm.request_focus(id.with("te")));
        }
        resp
    }

    fn credentials_step(&mut self, ui: &mut Ui, m: &mut Model, working: bool, failure: Option<&Failure>) {
        step_title(ui, "Sign in", false);
        ui.add_space(18.0);
        let invalid = self.email_invalid;
        let er = self.field(ui, "email", Some(Icon::Mail), "Email", !working, false, invalid);
        if er.changed() {
            self.email_invalid = false;
        }
        if self.email_invalid {
            ui.add_space(4.0);
            para(ui, "Enter a valid email address", 12.0, BAD);
        }
        ui.add_space(12.0);
        let enter_email = er.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if enter_email {
            self.focus_next = Some("password");
        }
        let pr = self.field(ui, "password", Some(Icon::Lock), "Password", !working, true, false);
        let enter_pw = pr.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.add_space(12.0);
        // The country, shown like a field; opens the picker.
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::hover());
        let resp = click_enabled(ui, r, Id::unique("country-field"), !working);
        ui.painter().rect_filled(r, 12, if resp.hovered() { white(0x06) } else { Color32::TRANSPARENT });
        ui.painter().rect_stroke(r, 12, Stroke::new(1.0, Color32::from_rgb(0x2E, 0x34, 0x40)), StrokeKind::Inside);
        let fr = Rect::from_center_size(Pos2::new(r.left() + 26.0, r.center().y), Vec2::new(24.0, 18.0));
        if !crate::flags::paint(ui, &self.country, fr) {
            icons::paint_at(ui.painter(), Icon::Globe, fr.center(), 20.0, MUTED);
        }
        text(ui, Pos2::new(r.left() + 48.0, r.center().y - 10.0), Align2::LEFT_CENTER, "Country / Region", font(12.0), MUTED);
        let mut x = r.right() - 30.0;
        icons::paint_at(ui.painter(), Icon::Down, Pos2::new(x + 8.0, r.center().y), 18.0, MUTED);
        x -= 6.0;
        let cr = text(ui, Pos2::new(x, r.center().y), Align2::RIGHT_CENTER, &self.country, bold(13.0), MUTED);
        let mut name_right = cr.left() - 10.0;
        if let Some(tag) = self.country_source {
            let tw = text_width(ui, tag, bold(11.0)) + 14.0;
            let tr = Rect::from_min_size(Pos2::new(cr.left() - 10.0 - tw, r.center().y - 10.0), Vec2::new(tw, 20.0));
            ui.painter().rect_filled(tr, 6, alpha(ACCENT, 0.14));
            text(ui, tr.center(), Align2::CENTER_CENTER, tag, bold(11.0), ACCENT);
            name_right = tr.left() - 10.0;
        }
        let name = countries::name(&self.country).unwrap_or("?");
        text_clipped(ui, Pos2::new(r.left() + 48.0, r.center().y + 10.0), Align2::LEFT_CENTER, name, font(15.5), if working { MUTED } else { TEXT }, name_right - r.left() - 48.0);
        if resp.clicked() {
            self.picker = Some((ui.ctx().cumulative_pass_nr(), String::new()));
        }
        ui.add_space(6.0);
        para(ui, "Use the country your eufy account was registered in; it picks eufy's server region.", 12.0, MUTED);
        if let Some(f) = failure {
            ui.add_space(14.0);
            error_banner(ui, f);
        }
        ui.add_space(18.0);
        let ok = !self.email.trim().is_empty() && !self.password.is_empty();
        if (primary_button(ui, "Sign in", "Signing in…", ok, working, Id::unique("signin-btn")) || (enter_pw && ok)) && !working {
            let e = self.email.trim().to_string();
            if !valid_email(&e) {
                self.email_invalid = true;
                self.focus_next = Some("email");
            } else {
                let pw = std::mem::take(&mut self.password);
                m.sign_in(e, pw, self.country.clone());
            }
        }
        ui.add_space(8.0);
    }

    fn captcha_step(&mut self, ui: &mut Ui, m: &mut Model, working: bool, failure: Option<&Failure>) {
        if step_title(ui, "Security check", !working) {
            return self.start_over(m);
        }
        ui.add_space(6.0);
        let retry = self.captcha.as_ref().map(|c| c.0).unwrap_or(false);
        para(ui, if retry { "That wasn't right. Try this one." } else { "eufy wants to be sure you're not a robot. Type the characters in the picture." }, 13.5, if retry { BAD } else { MUTED });
        ui.add_space(14.0);
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 88.0), Sense::hover());
        ui.painter().rect_filled(r, 12, Color32::WHITE);
        match self.captcha.as_ref().and_then(|c| c.1.as_ref()) {
            Some(t) => {
                let [w, h] = t.resolution();
                let inner = r.shrink(8.0);
                let s = (inner.width() / w as f32).min(inner.height() / h as f32);
                let ir = Rect::from_center_size(inner.center(), Vec2::new(w as f32 * s, h as f32 * s));
                ui.painter().image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                text(ui, r.center(), Align2::CENTER_CENTER, "The picture didn't load. Go back and sign in again.", font(13.0), Color32::from_rgb(0x55, 0x5B, 0x66));
            }
        }
        ui.add_space(14.0);
        let ar = self.field(ui, "answer", None, "Characters", !working, false, false);
        let enter = ar.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if let Some(f) = failure {
            ui.add_space(14.0);
            error_banner(ui, f);
        }
        ui.add_space(18.0);
        let ok = !self.answer.trim().is_empty();
        if (primary_button(ui, "Continue", "Checking…", ok, working, Id::unique("captcha-btn")) || (enter && ok)) && !working {
            let a = self.answer.trim().to_string();
            self.answer.clear();
            m.captcha(a);
        }
        ui.add_space(4.0);
        if secondary_button(ui, "Use a different account", !working, Id::unique("captcha-back")) {
            self.start_over(m);
        }
    }

    fn code_step(&mut self, ui: &mut Ui, m: &mut Model, working: bool, failure: Option<&Failure>) {
        let by_email = self.code_method.as_deref().map(|x| x.eq_ignore_ascii_case("email")).unwrap_or(true);
        if step_title(ui, if by_email { "Check your email" } else { "Enter the code" }, !working) {
            return self.start_over(m);
        }
        ui.add_space(6.0);
        let msg = if by_email { "eufy sent a verification code to your account's email address. Enter it below.".to_string() } else { format!("eufy sent a verification code by {}. Enter it below.", self.code_method.clone().unwrap_or_default()) };
        para(ui, &msg, 13.5, MUTED);
        ui.add_space(16.0);
        let cr = self.field(ui, "code", None, "Verification code", !working, false, false);
        let enter = cr.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.add_space(6.0);
        para(ui, "Can't find it? Check your spam folder. Codes expire after a few minutes; to get a new one, start over.", 12.0, MUTED);
        if let Some(f) = failure {
            ui.add_space(14.0);
            error_banner(ui, f);
        }
        ui.add_space(18.0);
        let ok = self.code.len() >= 4;
        if (primary_button(ui, "Verify", "Verifying…", ok, working, Id::unique("code-btn")) || (enter && ok)) && !working {
            m.verify(self.code.clone());
        }
        ui.add_space(4.0);
        if secondary_button(ui, "Use a different account", !working, Id::unique("code-back")) {
            self.start_over(m);
        }
    }

    fn start_over(&mut self, m: &mut Model) {
        self.password.clear();
        self.answer.clear();
        self.code.clear();
        m.restart_sign_in();
    }

    /// Takes the IP services' answer when it comes, unless the user has picked a country meanwhile.
    fn guess_country(&mut self, _ui: &Ui) {
        let Some(rx) = &self.ip_guess else { return };
        match rx.try_recv() {
            Ok(found) => {
                self.ip_guess = None;
                let auto = !self.picked && self.country_source != Some("Last used");
                if let (Some(c), true) = (found.filter(|c| countries::is_valid(c)), auto) {
                    self.country = c;
                    self.country_source = Some("Detected");
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.ip_guess = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    fn country_picker(&mut self, ui: &mut Ui) {
        let Some((opened, mut q)) = self.picker.take() else { return };
        let screen = ui.ctx().content_rect();
        ui.painter().clone().with_layer_id(egui::LayerId::new(egui::Order::Middle, Id::unique("dim"))).rect_filled(screen, 0, black(0x99));
        let mut picked: Option<String> = None;
        let (_, close) = popup(ui, Id::unique("country-picker"), screen.center(), Align2::CENTER_CENTER, 440.0f32.min(screen.width() - 60.0), opened, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let (hr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
            text(ui, Pos2::new(hr.left() + 4.0, hr.center().y), Align2::LEFT_CENTER, "Country / Region", bold(18.0), TEXT);
            let te = ui.add(egui::TextEdit::singleline(&mut q).hint_text("Search by name or code").desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8)));
            if ui.ctx().cumulative_pass_nr() <= opened + 1 {
                te.request_focus();
            }
            let results = countries::search(&q);
            if te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                picked = results.first().map(|r| r.0.to_string());
            }
            egui::ScrollArea::vertical().max_height((screen.height() - 220.0).clamp(200.0, 480.0)).show(ui, |ui| {
                if results.is_empty() {
                    para(ui, &format!("No country matches “{}”.", q.trim()), 14.0, MUTED);
                }
                for (code, name) in results {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let resp = click(ui, r, Id::unique(("cty", code)));
                    let sel = code == self.country;
                    if sel || resp.hovered() {
                        ui.painter().rect_filled(r, 8, if sel { alpha(ACCENT, 0.10) } else { white(0x0A) });
                    }
                    crate::flags::paint(ui, code, Rect::from_center_size(Pos2::new(r.left() + 22.0, r.center().y), Vec2::new(24.0, 18.0)));
                    text_clipped(ui, Pos2::new(r.left() + 44.0, r.center().y), Align2::LEFT_CENTER, name, font(15.0), TEXT, r.width() - 124.0);
                    text(ui, Pos2::new(r.right() - 40.0, r.center().y), Align2::RIGHT_CENTER, code, font(13.0), MUTED);
                    if sel {
                        icons::paint_at(ui.painter(), Icon::Check, Pos2::new(r.right() - 18.0, r.center().y), 18.0, ACCENT);
                    }
                    if resp.clicked() {
                        picked = Some(code.to_string());
                    }
                }
            });
        });
        if let Some(c) = picked {
            self.country = c;
            self.country_source = None;
            self.picked = true;
        } else if !close {
            self.picker = Some((opened, q));
        }
    }
}

/// Asks the IP services in the background; the answer arrives on the channel (and repaints).
fn ask_ip_country(ctx: &egui::Context) -> std::sync::mpsc::Receiver<Option<String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    crate::rt::rt().spawn(async move {
        let _ = tx.send(eufy_core::geo::country_from_ip().await);
        ctx.request_repaint();
    });
    rx
}

fn step_title(ui: &mut Ui, title: &str, back: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    let mut x = r.left();
    let mut clicked = false;
    if back {
        let br = Rect::from_min_size(r.min, Vec2::splat(34.0));
        let resp = click(ui, br, Id::unique("step-back")).on_hover_text("Back to sign in");
        ui.painter().rect_filled(br, 10, if resp.hovered() { Color32::from_rgb(0x2A, 0x2F, 0x3A) } else { PANEL2 });
        icons::paint_at(ui.painter(), Icon::Back, br.center(), 18.0, TEXT);
        clicked = resp.clicked();
        x += 44.0;
    }
    text(ui, Pos2::new(x, r.center().y), Align2::LEFT_CENTER, title, bold(19.0), TEXT);
    clicked
}

fn brand(ui: &mut Ui, center: bool, subtitle: Option<&str>) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 60.0), Sense::hover());
    let mx = if center { r.center().x } else { r.left() + 30.0 };
    brand_mark(ui, Rect::from_center_size(Pos2::new(mx, r.center().y), Vec2::splat(60.0)));
    ui.add_space(14.0);
    let (tr, _) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::hover());
    let ww = text_width(ui, "eufyX", bold(26.0));
    wordmark(ui, Pos2::new(if center { tr.center().x - ww / 2.0 } else { tr.left() }, tr.center().y), 26.0);
    if let Some(s) = subtitle {
        ui.add_space(4.0);
        if center {
            let g = ui.painter().layout(s.to_string(), font(14.5), MUTED, w);
            let (sr, _) = ui.allocate_exact_size(Vec2::new(w, g.size().y), Sense::hover());
            ui.painter().galley(Pos2::new(sr.center().x - g.size().x / 2.0, sr.top()), g, MUTED);
        } else {
            para(ui, s, 14.5, MUTED);
        }
    }
}

fn privacy(ui: &mut Ui) {
    let w = ui.available_width().min(420.0);
    let g = ui.painter().layout(if cfg!(target_os = "macos") { "Your password goes straight from this computer to eufy and is never stored. The session is kept encrypted for your Mac account (its key is in your Keychain). This app signs in on eufy's web-portal slot, so your phones stay signed in." } else { "Your password goes straight from this computer to eufy and is never stored. The session is kept encrypted for your Windows account (DPAPI). This app signs in on eufy's web-portal slot, so your phones stay signed in." }.to_string(), font(12.0), MUTED, w - 22.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), g.size().y), Sense::hover());
    let x0 = r.left() + (r.width() - w) / 2.0;
    icons::paint_at(ui.painter(), Icon::Lock, Pos2::new(x0 + 7.0, r.top() + 8.0), 14.0, MUTED);
    ui.painter().galley(Pos2::new(x0 + 22.0, r.top()), g, MUTED);
}

fn error_banner(ui: &mut Ui, f: &Failure) {
    egui::Frame::new().fill(alpha(BAD, 0.12)).stroke(Stroke::new(1.0, alpha(BAD, 0.35))).corner_radius(12).inner_margin(egui::Margin::symmetric(14, 11)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        para(ui, &f.title, 13.5, Color32::from_rgb(0xFF, 0x9A, 0x93));
        if let Some(d) = &f.detail {
            para(ui, d, 12.0, MUTED);
        }
    });
}
