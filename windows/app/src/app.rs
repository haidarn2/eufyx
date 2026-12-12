//! Navigation (Android's MainActivity + MainTabs): sign-in until signed in; then the tabs (Cameras, Events,
//! Settings: a rail down the side when the window is wide, a floating bar at the foot when narrow), the player,
//! a HomeBase's page, a camera's page and its activity zone editor. Esc goes back.

use std::sync::Arc;

use chrono::NaiveDate;
use egui::{Align2, Color32, Id, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use eufy_core::{AuthState, RecordedEvent};

use crate::home::HomeAction;
use crate::icons::{self, Icon};
use crate::model::Model;
use crate::player::PlayerScreen;
use crate::theme::*;
use crate::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Cameras,
    Events,
    Settings,
}

/// Where closing a page returns.
#[derive(Clone)]
pub enum Back {
    Home,
    Grid,
    HomeBase(String),
    Camera(String),
}

pub enum Screen {
    Home,
    Player(Box<PlayerScreen>, Back),
    HomeBase(String),
    Camera(String),
    /// Live from several cameras at once.
    Grid(Box<crate::grid::GridScreen>),
    /// A smart lock's page.
    Lock(String),
    /// The face roster.
    People,
    /// Settings → Notifications.
    Notifications,
    /// A camera's activity zone editor (from its page).
    Zones(String),
}

/// What a page asks the navigation to do.
pub enum Nav {
    Back,
    Player { sn: String, tab: &'static str, event: Option<RecordedEvent> },
    /// The player at a moment (unix seconds): the event that starts there (a notification's click).
    PlayerAt { sn: String, at: i64 },
    Notifications,
    Events { sn: String, day: NaiveDate },
    HomeBase(String),
    Camera(String),
    Grid,
    Lock(String),
    People,
    /// The Events tab showing one person's events: (person id, label, when their face pictures were taken).
    PersonEvents(String, String, Vec<String>),
    /// A camera's activity zone editor.
    Zones(String),
}

pub struct Media {
    pub gpu: Arc<eufy_media::Gpu>,
    pub renderer: Arc<eufy_media::VideoRenderer>,
    pub repaint: Arc<dyn Fn() + Send + Sync>,
}

pub struct App {
    pub model: Model,
    pub screen: Screen,
    pub tab: Tab,
    media: Media,
    signin: crate::signin::SignIn,
    events: crate::events::EventsUi,
    homebase: Option<crate::homebase::HomeBaseUi>,
    camera: Option<crate::camera::CameraUi>,
    lock: Option<crate::lock_page::LockUi>,
    people: Option<crate::people::PeopleUi>,
    zones: Option<crate::zones::ZonesUi>,
    edits: crate::event_edit::EventEdits,
    downloads: crate::downloads::Downloads,
    updates: crate::updates::Updater,
    /// Event notifications (push + toasts).
    pub alerts: crate::notify::Alerts,
    /// A notification's click waiting for the sign-in and the device list.
    pending_link: Option<String>,
    /// Tests: `EUFYX_START` = "grid" | "live:<serial>" | "camera:<serial>" | "lock:<serial>" | "people" | "events" opens
    /// that once the cameras are known; `EUFYX_SELFTEST=zones` opens the S4's (else the first camera's) zone editor.
    start: Option<String>,
}

fn fullscreen_id() -> egui::Id { egui::Id::unique("want-fullscreen") }

/// Ask for the window to fill the screen (borderless) or not; applied after this frame.
pub fn want_fullscreen(ctx: &egui::Context, on: bool) { ctx.data_mut(|d| d.insert_temp(fullscreen_id(), on)); }

/// A full-screen change a screen asked for this frame (see [`want_fullscreen`]); the window applies it.
pub fn take_fullscreen_request(ctx: &egui::Context) -> Option<bool> { ctx.data_mut(|d| d.remove_temp::<bool>(fullscreen_id())) }

impl App {
    pub fn new(ctx: &egui::Context, media: Media) -> App {
        let model = Model::new(ctx);
        let signin = crate::signin::SignIn::new(&model);
        let start = std::env::var("EUFYX_START").ok().filter(|s| !s.is_empty())
            .or_else(|| (std::env::var("EUFYX_SELFTEST").as_deref() == Ok("zones")).then(|| "zones".to_string()));
        let edits = crate::event_edit::EventEdits::new(ctx);
        let alerts = crate::notify::Alerts::new(ctx, model.log_fn());
        App { model, screen: Screen::Home, tab: Tab::Cameras, media, signin, events: crate::events::EventsUi::default(), homebase: None, camera: None, lock: None, people: None, zones: None, edits, downloads: Default::default(), updates: Default::default(), alerts, pending_link: None, start }
    }

    pub fn in_player(&self) -> bool { matches!(self.screen, Screen::Player(..)) }

    pub fn on_background(&mut self) {
        if let Screen::Player(p, _) = &mut self.screen {
            p.ctl.on_background();
        }
        if let Screen::Grid(g) = &mut self.screen {
            g.on_background();
        }
        self.model.on_background();
    }

    pub fn on_foreground(&mut self) {
        self.model.on_foreground();
        if let Screen::Player(p, _) = &mut self.screen {
            p.ctl.on_foreground(&mut self.model);
        }
        if let Screen::Grid(g) = &mut self.screen {
            g.on_foreground(&mut self.model);
        }
    }

    pub fn close(&mut self) {
        if let Screen::Player(p, _) = &mut self.screen {
            p.ctl.close(&mut self.model);
        }
        if let Screen::Grid(g) = &mut self.screen {
            g.close(&mut self.model);
        }
        self.screen = Screen::Home;
        self.alerts.shutdown();
        self.model.close();
    }

    fn sync_alerts(&mut self) {
        let signed = matches!(self.model.auth_state, Some(AuthState::SignedIn { .. }));
        let store = self.model.session_store();
        self.alerts.sync(signed, &self.model.settings, &store);
    }

    /// Hidden (in the tray, or minimised: no frames drawn): keep up with background results (the sign-in at a
    /// start in the tray) and the notifications.
    pub fn background_tick(&mut self) {
        self.model.poll();
        self.sync_alerts();
    }

    /// A notification was clicked (the window is back already): open what it's about once signed in.
    pub fn open_link(&mut self, link: String) { self.pending_link = Some(link); }

    fn open_player(&mut self, sn: String, tab: &'static str, event: Option<RecordedEvent>, at: Option<i64>, back: Back) {
        if let Screen::Player(p, _) = &mut self.screen {
            p.ctl.close(&mut self.model);
        }
        // One live stream per camera: the grid's stop before the player's starts.
        if let Screen::Grid(g) = &mut self.screen {
            g.close(&mut self.model);
        }
        let p = PlayerScreen::new(&mut self.model, &self.media, &sn, tab, event, at);
        self.screen = Screen::Player(Box::new(p), back);
    }

    fn go(&mut self, nav: Nav) {
        match nav {
            Nav::Back => {
                let back = match std::mem::replace(&mut self.screen, Screen::Home) {
                    Screen::Player(mut p, back) => {
                        p.ctl.close(&mut self.model);
                        back
                    }
                    Screen::HomeBase(_) => {
                        self.homebase = None;
                        Back::Home
                    }
                    Screen::Camera(_) => {
                        self.camera = None;
                        Back::Home
                    }
                    Screen::Grid(mut g) => {
                        g.close(&mut self.model);
                        Back::Home
                    }
                    Screen::Lock(_) => {
                        self.lock = None;
                        Back::Home
                    }
                    Screen::People => {
                        self.people = None;
                        Back::Home
                    }
                    Screen::Notifications => Back::Home,
                    Screen::Zones(sn) => {
                        self.zones = None;
                        if let Some(c) = &mut self.camera {
                            c.zones_closed();
                        }
                        Back::Camera(sn)
                    }
                    Screen::Home => {
                        if self.tab != Tab::Cameras {
                            self.tab = Tab::Cameras;
                        }
                        Back::Home
                    }
                };
                self.screen = match back {
                    Back::Home => Screen::Home,
                    Back::Grid => Screen::Grid(Box::new(crate::grid::GridScreen::new(&mut self.model, &self.media))),
                    Back::HomeBase(sn) => Screen::HomeBase(sn),
                    Back::Camera(sn) => Screen::Camera(sn),
                };
            }
            Nav::Player { sn, tab, event } => {
                let back = match &self.screen {
                    Screen::HomeBase(s) => Back::HomeBase(s.clone()),
                    Screen::Camera(s) => Back::Camera(s.clone()),
                    Screen::Grid(_) => Back::Grid,
                    _ => Back::Home,
                };
                self.open_player(sn, tab, event, None, back);
            }
            Nav::PlayerAt { sn, at } => {
                let back = match &self.screen {
                    Screen::HomeBase(s) => Back::HomeBase(s.clone()),
                    Screen::Camera(s) => Back::Camera(s.clone()),
                    Screen::Grid(_) => Back::Grid,
                    _ => Back::Home,
                };
                // Opened straight at the moment: the day loads once.
                self.open_player(sn, "playback", None, Some(at), back);
            }
            Nav::Notifications => self.screen = Screen::Notifications,
            Nav::Events { sn, day } => {
                if let Screen::Player(p, _) = &mut self.screen {
                    p.ctl.close(&mut self.model);
                }
                self.screen = Screen::Home;
                self.homebase = None;
                self.camera = None;
                self.model.events_camera = Some(sn);
                self.model.load_events(Some(day));
                self.tab = Tab::Events;
            }
            Nav::HomeBase(sn) => {
                self.homebase = None;
                self.screen = Screen::HomeBase(sn);
            }
            Nav::Camera(sn) => {
                self.camera = None;
                self.screen = Screen::Camera(sn);
            }
            Nav::Grid => {
                if let Screen::Player(p, _) = &mut self.screen {
                    p.ctl.close(&mut self.model);
                }
                self.screen = Screen::Grid(Box::new(crate::grid::GridScreen::new(&mut self.model, &self.media)));
            }
            Nav::Lock(sn) => {
                self.lock = None;
                self.screen = Screen::Lock(sn);
            }
            Nav::Zones(sn) => {
                self.zones = None;
                self.screen = Screen::Zones(sn);
            }
            Nav::People => {
                self.people = None;
                self.screen = Screen::People;
            }
            Nav::PersonEvents(id, label, seen) => {
                self.people = None;
                self.screen = Screen::Home;
                self.model.events_camera = None;
                self.events.person = Some((id, label));
                self.events.person_seen = seen.iter().filter_map(|t| chrono::NaiveDateTime::parse_from_str(t.get(..19).unwrap_or(""), "%Y-%m-%d %H:%M:%S").ok()).collect();
                self.model.events_scroll_top += 1;
                if self.tab != Tab::Events {
                    self.select_tab(Tab::Events);
                }
            }
        }
    }

    pub fn ui(&mut self, root: &mut Ui) {
        self.model.poll();
        self.sync_alerts();
        let full = root.max_rect();
        root.painter().rect_filled(full, 0, BG);
        let signed_in = matches!(self.model.auth_state, Some(AuthState::SignedIn { .. }));
        if !signed_in {
            if let Some(st) = self.model.auth_state.clone() {
                // Signed out (or the session expired): every page of the old session goes, straight to the home
                // screen (not "back": from a player that could reopen the grid's streams on the signed-out backend).
                if !matches!(self.screen, Screen::Home) {
                    match std::mem::replace(&mut self.screen, Screen::Home) {
                        Screen::Player(mut p, _) => p.ctl.close(&mut self.model),
                        Screen::Grid(mut g) => g.close(&mut self.model),
                        _ => {}
                    }
                    (self.homebase, self.camera, self.lock, self.people, self.zones) = (None, None, None, None, None);
                }
                self.signin.show(root, &mut self.model, &st);
                return;
            }
        }
        if self.start.is_some() && signed_in && !self.model.home.cameras.is_empty() {
            let s = self.start.take().unwrap_or_default();
            if s == "grid" {
                self.go(Nav::Grid);
            } else if let Some(sn) = s.strip_prefix("live:") {
                self.go(Nav::Player { sn: sn.to_string(), tab: "live", event: None });
            } else if let Some(sn) = s.strip_prefix("camera:") {
                self.go(Nav::Camera(sn.to_string()));
            } else if let Some(sn) = s.strip_prefix("lock:") {
                self.go(Nav::Lock(sn.to_string()));
            } else if s == "people" {
                self.go(Nav::People);
            } else if s == "events" {
                self.select_tab(Tab::Events);
            } else if s == "zones" {
                let cams = &self.model.home.cameras;
                if let Some(sn) = cams.iter().find(|d| d.dual_lens()).or(cams.first()).map(|d| d.sn.clone()) {
                    self.go(Nav::Zones(sn));
                }
            }
        }
        if signed_in && !self.model.home.cameras.is_empty() {
            if let Some(link) = self.pending_link.take() {
                match crate::notify::parse_link(&link) {
                    crate::notify::Link::Show => {}
                    crate::notify::Link::Event(sn, at) => self.go(Nav::PlayerAt { sn, at }),
                    crate::notify::Link::Live(sn) => self.go(Nav::Player { sn, tab: "live", event: None }),
                    crate::notify::Link::Latest(sn) => self.go(Nav::Player { sn, tab: "playback", event: None }),
                }
            }
        }
        let esc = root.input(|i| i.key_pressed(Key::Escape)) && !root.ctx().egui_wants_keyboard_input() && !self.edits.dialog_open();
        // (macOS: ⌘R too.)
        let f5 = root.input(|i| i.key_pressed(Key::F5) || (cfg!(target_os = "macos") && i.modifiers.mac_cmd && i.key_pressed(Key::R)));
        let mut nav: Option<Nav>;
        // Only the Events tab keeps today's events fresh (not a player or page opened from it).
        if !matches!(self.screen, Screen::Home) {
            self.model.events_watched = false;
        }
        match &mut self.screen {
            Screen::Player(p, _) => {
                nav = p.show(root, &mut self.model);
                if esc && nav.is_none() && !p.consumed_escape() {
                    nav = Some(Nav::Back);
                }
            }
            Screen::HomeBase(sn) => {
                let sn = sn.clone();
                let hb = self.homebase.get_or_insert_with(|| crate::homebase::HomeBaseUi::new(&self.model, &sn));
                nav = hb.show(root, &mut self.model, f5);
                if esc && nav.is_none() {
                    nav = Some(Nav::Back);
                }
            }
            Screen::Camera(sn) => {
                let sn = sn.clone();
                let c = self.camera.get_or_insert_with(|| crate::camera::CameraUi::new(&self.model, &sn));
                nav = c.show(root, &mut self.model, f5);
                if esc && nav.is_none() && !c.consumed_escape() {
                    nav = Some(Nav::Back);
                }
            }
            Screen::Grid(g) => {
                let popup = g.picker_open();
                nav = g.show(root, &mut self.model);
                if esc && nav.is_none() && !popup {
                    nav = Some(Nav::Back);
                }
            }
            Screen::Lock(sn) => {
                let sn = sn.clone();
                let l = self.lock.get_or_insert_with(|| crate::lock_page::LockUi::new(&self.model, &sn));
                nav = l.show(root, &mut self.model, f5);
                if esc && nav.is_none() && !l.consumed_escape() {
                    nav = Some(Nav::Back);
                }
            }
            Screen::People => {
                let p = self.people.get_or_insert_with(|| crate::people::PeopleUi::new(&self.model));
                let (n, pick) = p.show(root, &mut self.model, f5);
                nav = n.or(pick.map(|(id, label, seen)| Nav::PersonEvents(id, label, seen)));
                if esc && nav.is_none() {
                    nav = Some(Nav::Back);
                }
            }
            Screen::Notifications => {
                nav = crate::notify_page::show(root, &mut self.model, &self.alerts);
                if esc && nav.is_none() {
                    nav = Some(Nav::Back);
                }
            }
            Screen::Zones(sn) => {
                let sn = sn.clone();
                let z = self.zones.get_or_insert_with(|| crate::zones::ZonesUi::new(&self.model, &sn));
                nav = z.show(root, &mut self.model, f5);
                if esc && nav.is_none() {
                    nav = Some(Nav::Back);
                }
            }
            Screen::Home => {
                let popup = self.tab == Tab::Events && self.events.popup_open();
                nav = self.tabs(root, f5);
                if esc && nav.is_none() && !popup && self.tab != Tab::Cameras {
                    self.tab = Tab::Cameras;
                }
            }
        }
        // Favourites and deletes asked for by an event row (the Events tab or the player's list).
        self.edits.show(root, &mut self.model);
        // Clip downloads asked for by an event row or a selection.
        // (Saved clips keep their check only until the events page is left.)
        if self.tab != Tab::Events {
            crate::downloads::forget_saved(root.ctx());
        }
        self.downloads.show(root, &mut self.model);
        self.updates.show(root, &mut self.model);
        // (A player keeps its own list of the day's events: the star and the row there follow too.)
        let changes = std::mem::take(&mut self.edits.changes);
        if let Screen::Player(p, _) = &mut self.screen {
            for c in &changes {
                p.ctl.apply_edit(c);
            }
        }
        if let Some(n) = nav {
            self.go(n);
            root.ctx().request_repaint();
        }
    }

    fn tabs(&mut self, root: &mut Ui, f5: bool) -> Option<Nav> {
        let full = root.max_rect();
        let wide = full.width() >= 600.0;
        let rail_w = if wide { 84.0 } else { 0.0 };
        let page = Rect::from_min_max(Pos2::new(full.left() + rail_w, full.top()), full.max);
        let bar_space = if wide { 0.0 } else { 62.0 + 20.0 };
        let mut nav = None;
        // Each tab's page.
        let page_rect = Rect::from_min_max(page.min, Pos2::new(page.right(), page.bottom() - bar_space));
        let mut child = root.new_child(egui::UiBuilder::new().max_rect(page_rect).id_salt(("tab", self.tab as u8)));
        child.set_clip_rect(page_rect);
        self.model.events_watched = self.tab == Tab::Events;
        match self.tab {
            Tab::Cameras => {
                if f5 {
                    self.model.refresh(false);
                }
                if let Some(a) = crate::home::show(&mut child, &mut self.model, &mut self.updates) {
                    nav = Some(match a {
                        HomeAction::Player(sn, tab) => Nav::Player { sn, tab, event: None },
                        HomeAction::Events(sn) => Nav::Events { sn, day: crate::util::today() },
                        HomeAction::Details(sn) => Nav::Camera(sn),
                        HomeAction::HomeBase(sn) => Nav::HomeBase(sn),
                        HomeAction::Grid => Nav::Grid,
                        HomeAction::Lock(sn) => Nav::Lock(sn),
                    });
                }
            }
            Tab::Events => {
                if let Some(e) = self.events.show(&mut child, &mut self.model, f5) {
                    nav = Some(Nav::Player { sn: e.sn.clone(), tab: "playback", event: Some(e) });
                }
                if std::mem::take(&mut self.events.open_people) {
                    nav = Some(Nav::People);
                }
            }
            Tab::Settings => {
                if let Some(n) = crate::settings_page::show(&mut child, &mut self.model, &self.alerts, &mut self.updates) {
                    nav = Some(n);
                }
            }
        }
        // The rail, or the floating bar.
        let tabs = [(Tab::Cameras, "Cameras", Icon::Cams), (Tab::Events, "Events", Icon::Bell), (Tab::Settings, "Settings", Icon::Settings)];
        if wide {
            let rail = Rect::from_min_size(full.min, Vec2::new(rail_w, full.height()));
            root.painter().rect_filled(rail, 0, PANEL);
            for (i, (t, label, icon)) in tabs.iter().enumerate() {
                let y = if *t == Tab::Settings { rail.bottom() - 16.0 - 64.0 } else { rail.top() + 16.0 + i as f32 * 72.0 };
                let r = Rect::from_min_size(Pos2::new(rail.center().x - 34.0, y), Vec2::new(68.0, 64.0));
                let resp = click(root, r, Id::unique(("rail", i)));
                let on = self.tab == *t;
                let fill = if on { alpha(ACCENT, 0.16) } else if resp.hovered() { white(0x0C) } else { Color32::TRANSPARENT };
                root.painter().rect_filled(r, 16, fill);
                icons::paint_at(root.painter(), *icon, Pos2::new(r.center().x, r.top() + 22.0), 22.0, if on { ACCENT } else { MUTED });
                text(root, Pos2::new(r.center().x, r.top() + 46.0), Align2::CENTER_CENTER, label, if on { bold(11.0) } else { font(11.0) }, if on { TEXT } else { MUTED });
                if resp.clicked() {
                    self.select_tab(*t);
                }
            }
        } else {
            let w = (full.width() - 32.0).min(420.0);
            let bar = Rect::from_min_size(Pos2::new(full.center().x - w / 2.0, full.bottom() - 10.0 - 62.0), Vec2::new(w, 62.0));
            root.painter().rect_filled(bar, 31, Color32::from_rgba_unmultiplied(0x15, 0x18, 0x1E, 0xF7));
            root.painter().rect_stroke(bar, 31, Stroke::new(1.0, white(0x1A)), StrokeKind::Inside);
            let inner = bar.shrink(5.0);
            let slot = inner.width() / 3.0;
            let idx = tabs.iter().position(|t| t.0 == self.tab).unwrap_or(0) as f32;
            let x = root.ctx().animate_value_with_time(Id::unique("bar-pill"), idx, 0.18);
            root.painter().rect_filled(Rect::from_min_size(Pos2::new(inner.left() + slot * x, inner.top()), Vec2::new(slot, inner.height())), 26, alpha(ACCENT, 0.16));
            for (i, (t, label, icon)) in tabs.iter().enumerate() {
                let r = Rect::from_min_size(Pos2::new(inner.left() + slot * i as f32, inner.top()), Vec2::new(slot, inner.height()));
                let resp = click(root, r, Id::unique(("bar", i)));
                let on = self.tab == *t;
                let col = if on { ACCENT } else if resp.hovered() { TEXT } else { MUTED };
                icons::paint_at(root.painter(), *icon, Pos2::new(r.center().x, r.center().y - 8.0), 22.0, col);
                text(root, Pos2::new(r.center().x, r.center().y + 14.0), Align2::CENTER_CENTER, label, if on { bold(11.0) } else { font(11.0) }, if on { TEXT } else { MUTED });
                if resp.clicked() {
                    self.select_tab(*t);
                }
            }
        }
        let _ = Sense::hover();
        nav
    }

    fn select_tab(&mut self, t: Tab) {
        if t == Tab::Events && self.tab != Tab::Events {
            // Fresh each time the page is shown (the HomeBase answers from its cache for 30 s).
            self.model.events_watched = true;
            self.model.load_events(None);
        }
        self.tab = t;
    }
}
