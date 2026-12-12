//! eufyX for Windows and macOS: a native app (no runtime). On Windows one Direct3D 11 device draws the UI (egui, our
//! own painter) and the video (decoded on the GPU into textures on the same device by eufy-media), so a frame never
//! leaves the GPU. On macOS wgpu (Metal) draws both; VideoToolbox decodes.
//!
//! Redraws happen only on input, a background result, an animation, or a new video frame: idle, it does nothing.
#![windows_subsystem = "windows"]
#![allow(dead_code)]

mod app;
mod autoscroll;
mod cache;
mod camera;
mod capture;
mod countries;
mod device_pics;
mod dialog;
mod downloads;
mod event_edit;
mod events;
mod files;
mod flags;
mod fps_log;
#[cfg_attr(target_os = "macos", path = "mac/gfx.rs")]
mod gfx;
mod grid;
mod grid_layout;
mod homebase;
mod home;
mod icons;
mod jpeg;
mod lock_page;
mod model;
mod notify;
mod notify_page;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod painter;
mod people;
mod player;
mod player_ui;
mod ptz_more;
mod realtime;
mod rt;
mod settings;
mod settings_device;
mod settings_page;
mod signin;
mod store;
mod theme;
mod timeline;
#[cfg_attr(target_os = "macos", path = "mac/toast.rs")]
mod toast;
#[cfg_attr(target_os = "macos", path = "mac/tray.rs")]
mod tray;
mod updates;
mod util;
mod video;
#[cfg(windows)]
mod window_style;
mod wheel;
mod widgets;
mod zones;

use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Fullscreen, Window, WindowId};

/// Wakes the UI from other threads (a new video frame, a backend answer, the tray, a notification's click).
#[derive(Debug, Clone)]
pub enum UserEvent {
    Repaint,
    /// A frame is wanted by this time (egui's delayed repaints: a timer, a tooltip, the text cursor).
    RepaintAt(Instant),
    /// Bring the window back (the tray icon, a second launch).
    Show,
    /// Quit for real (the tray's menu).
    Quit,
    /// A notification was clicked: show the window and open what it's about (`notify::parse_link`).
    Open(String),
    /// The PC woke from sleep: reconnect what lives on a connection (the notifications' link to Google).
    Wake,
    /// Close the window as its close button does (macOS: ⌘W).
    Close,
}

/// How long the window may be minimised before streams and HomeBase sessions are dropped (as on Android).
const BACKGROUND_GRACE: Duration = Duration::from_secs(3);

struct Running {
    window: Arc<Window>,
    gfx: gfx::Gfx,
    #[cfg(windows)]
    painter: painter::Painter,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    app: app::App,
    repaint_at: Option<Instant>,
    hidden_since: Option<Instant>,
    backgrounded: bool,
    autoscroll: autoscroll::AutoScroll,
    wheel: wheel::Wheel,
    fps: Option<fps_log::FpsLog>,
    /// One refresh of the window's monitor (egui otherwise assumes 60 Hz for the first frame of an animation), and
    /// when it was last read: it's read again every few seconds, as the window may move to another monitor.
    refresh: (f32, Option<Instant>),
    /// The frame-rate test (`EUFYX_FPS_TEST`, see fps_log): when it starts and ends.
    fps_test: Option<(Instant, Instant)>,
    fps_test_began: Option<Instant>,
    /// The keyboard's modifiers now (for the window's own shortcuts).
    mods: winit::keyboard::ModifiersState,
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    running: Option<Running>,
    /// Started with `--tray` (Start with Windows): the window stays hidden until asked for.
    start_hidden: bool,
    /// Maximise when first shown (a hidden window can't be created maximised: that would show it).
    maximize_on_show: bool,
    /// Quitting has saved and closed everything (macOS also quits from its own menu, through `exiting`).
    closed: bool,
}

impl App {
    fn redraw(&mut self) {
        let Some(r) = self.running.as_mut() else { return };
        if r.gfx.size[0] == 0 || r.gfx.size[1] == 0 {
            return;
        }
        let started = Instant::now();
        let mut raw = r.egui_state.take_egui_input(&r.window);
        if r.refresh.1.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            let hz = r.window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).map(|mhz| mhz as f32 / 1000.0).filter(|hz| (24.0..=1000.0).contains(hz));
            r.refresh = (1.0 / hz.unwrap_or(60.0), Some(Instant::now()));
        }
        raw.predicted_dt = r.refresh.0;
        let gliding = r.wheel.filter(&mut raw);
        let scrolling = r.autoscroll.filter(&mut raw) || gliding;
        let (app, auto) = (&mut r.app, &r.autoscroll);
        let out = r.egui_ctx.run_ui(raw, |root| {
            app.ui(root);
            auto.paint(root.ctx());
        });
        r.egui_state.handle_platform_output(&r.window, out.platform_output);
        // A screen asked to fill the screen or to leave it (the player's full screen).
        if let Some(on) = app::take_fullscreen_request(&r.egui_ctx) {
            if on != r.window.fullscreen().is_some() {
                r.window.set_fullscreen(if on { Some(Fullscreen::Borderless(None)) } else { None });
            }
        }
        let ppp = out.pixels_per_point;
        let mut textures = out.textures_delta;
        let prims = r.egui_ctx.tessellate(out.shapes, ppp);
        let bg = theme::BG.to_normalized_gamma_f32();
        let built = Instant::now();
        r.gfx.begin(bg);
        let waited = Instant::now();
        #[cfg(windows)]
        {
            r.painter.update_textures(&r.gfx.ctx, &textures);
            if let Err(e) = r.painter.paint(&r.gfx.ctx, r.gfx.size, ppp, &prims) {
                eprintln!("paint: {e}");
            }
            r.gfx.present(true);
        }
        #[cfg(target_os = "macos")]
        r.gfx.paint(&textures, &prims, ppp);
        if let Some(f) = r.fps.as_mut() {
            f.frame(fps_log::Marks { start: started, built, waited, end: Instant::now() });
        }
        #[cfg(windows)]
        r.painter.free_textures(&textures);
        textures.clear();
        // egui asks for the next frame after a delay (animations, timers), or not at all (idle: no work).
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::MAX);
        r.repaint_at = if delay == Duration::ZERO { None } else { Instant::now().checked_add(delay) };
        let testing = r.fps_test.is_some_and(|(s, _)| Instant::now() >= s);
        if delay == Duration::ZERO || scrolling || testing {
            r.window.request_redraw();
        }
    }

    /// Bring the window back (from the tray, or minimised) and to the front.
    fn show_window(&mut self) {
        let max = std::mem::take(&mut self.maximize_on_show);
        let Some(r) = self.running.as_mut() else { return };
        r.window.set_visible(true);
        if max {
            r.window.set_maximized(true);
        }
        if r.window.is_minimized() == Some(true) {
            r.window.set_minimized(false);
        }
        r.window.focus_window();
        App::set_hidden(r, false);
    }

    /// Remember the window's size (not while full screen, minimised or hidden).
    fn save_window(r: &mut Running) {
        let scale = r.window.scale_factor();
        let s = r.window.inner_size().to_logical::<f64>(scale);
        let max = r.window.is_maximized();
        if r.window.fullscreen().is_none() && s.width > 0.0 && s.height > 0.0 && r.window.is_visible() != Some(false) {
            r.app.model.settings.set_window(s.width, s.height, max);
        }
    }

    fn quit(&mut self, el: &ActiveEventLoop) {
        self.close();
        el.exit();
    }

    /// Save the window's size, stop everything and take the tray icon away (once).
    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        if let Some(r) = self.running.as_mut() {
            App::save_window(r);
            r.app.close();
        }
        tray::remove();
        // Let the settings writer finish.
        std::thread::sleep(Duration::from_millis(50));
    }

    /// The window's close button (or ⌘W): into the tray while it keeps notifications coming, else quit.
    fn close_window(&mut self, el: &ActiveEventLoop) {
        let Some(r) = self.running.as_mut() else { return };
        if r.app.model.settings.tray_on_close() && tray::installed() {
            // Into the tray: the app keeps running (notifications). Closing means done watching: streams stop
            // now (not after the grace period a minimise gets), so nothing plays on behind the taskbar.
            App::save_window(r);
            #[cfg(target_os = "macos")]
            mac::window::hide(&r.window);
            #[cfg(windows)]
            r.window.set_visible(false);
            App::set_hidden(r, true);
            if !r.backgrounded {
                r.backgrounded = true;
                r.app.on_background();
            }
            if !r.app.model.settings.tray_hint_shown() {
                r.app.model.settings.set_tray_hint_shown();
                r.app.alerts.tray_hint();
            }
        } else {
            self.quit(el);
        }
    }

    fn set_hidden(r: &mut Running, hidden: bool) {
        if hidden {
            if r.hidden_since.is_none() {
                r.hidden_since = Some(Instant::now());
            }
        } else {
            r.hidden_since = None;
            if r.backgrounded {
                r.backgrounded = false;
                r.app.on_foreground();
            }
            r.window.request_redraw();
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        let saved = settings::Settings::load().window();
        let (w, h, max) = saved.unwrap_or((1280.0, 820.0, false));
        // The app icon embedded by build.rs (resource 1): title bar (small) and taskbar / Alt+Tab (large).
        #[cfg(windows)]
        use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
        #[cfg(windows)]
        let icon = |px: u32| winit::window::Icon::from_resource(1, Some(winit::dpi::PhysicalSize::new(px, px))).ok();
        let attrs = Window::default_attributes();
        #[cfg(windows)]
        let attrs = attrs.with_window_icon(icon(32)).with_taskbar_icon(icon(256));
        // (macOS: the title bar takes the app's colour, the title drawn over it; the Dock icon is the bundle's.)
        #[cfg(target_os = "macos")]
        let attrs = {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs.with_titlebar_transparent(true)
        };
        let attrs = attrs
            .with_title("eufyX")
            .with_theme(Some(winit::window::Theme::Dark))
            .with_inner_size(winit::dpi::LogicalSize::new(w.max(480.0), h.max(360.0)))
            .with_min_inner_size(winit::dpi::LogicalSize::new(480.0, 360.0))
            .with_visible(!self.start_hidden)
            .with_maximized(max && !self.start_hidden);
        self.maximize_on_show = max && self.start_hidden;
        let window = Arc::new(el.create_window(attrs).expect("window"));
        let size = window.inner_size();
        #[cfg(windows)]
        let (gpu, gfx, painter, renderer) = {
            // Again once the window exists: the attribute alone left the taskbar showing Windows' generic icon.
            {
                use winit::platform::windows::WindowExtWindows;
                window.set_taskbar_icon(icon(256));
            }
            let hwnd = match window.window_handle().expect("handle").as_raw() {
                RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as _),
                _ => unreachable!(),
            };
            window_style::apply(hwnd);
            // One device for UI and video: the media crate's (hardware, video support, multithread protected).
            let gpu = eufy_media::Gpu::new().expect("Direct3D 11 device");
            let gfx = gfx::Gfx::new(hwnd, gpu.device().clone(), gpu.context().clone(), [size.width, size.height]).expect("swap chain");
            let painter = painter::Painter::new(gpu.device()).expect("painter");
            let renderer = Arc::new(eufy_media::VideoRenderer::new(gpu.device()).expect("video renderer"));
            (gpu, gfx, painter, renderer)
        };
        #[cfg(target_os = "macos")]
        let (gpu, gfx, renderer) = {
            mac::window::style(&window);
            // The menu-bar icon, the Dock icon's click and waking from sleep need the running application.
            tray::install();
            let gpu = eufy_media::Gpu::new().expect("media");
            let gfx = gfx::Gfx::new(window.clone(), [size.width, size.height]).expect("Metal");
            let renderer = gfx.video.clone();
            (gpu, gfx, renderer)
        };
        let egui_ctx = egui::Context::default();
        theme::apply(&egui_ctx);
        let proxy = self.proxy.clone();
        // egui calls this for delayed requests too (`request_repaint_after`): only a zero delay is a frame now, or
        // every page with a timer on it would redraw at the display's rate.
        egui_ctx.set_request_repaint_callback(move |info| {
            let ev = if info.delay.is_zero() { Some(UserEvent::Repaint) } else { Instant::now().checked_add(info.delay).map(UserEvent::RepaintAt) };
            if let Some(ev) = ev {
                let _ = proxy.send_event(ev);
            }
        });
        let egui_state = egui_winit::State::new(egui_ctx.clone(), egui::ViewportId::ROOT, &window, Some(window.scale_factor() as f32), None, None);
        let p2 = self.proxy.clone();
        let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = p2.send_event(UserEvent::Repaint);
        });
        let app = app::App::new(&egui_ctx, app::Media { gpu, renderer, repaint });
        window.request_redraw();
        let hidden_since = self.start_hidden.then(Instant::now);
        self.running = Some(Running { window, gfx, #[cfg(windows)] painter, egui_ctx, egui_state, app, repaint_at: None, hidden_since, backgrounded: false, autoscroll: Default::default(), wheel: Default::default(), fps: fps_log::FpsLog::from_env(), refresh: (1.0 / 60.0, None), fps_test: fps_log::test_window(), fps_test_began: None, mods: Default::default() });
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::Show => self.show_window(),
            UserEvent::Quit => self.quit(el),
            UserEvent::Close => self.close_window(el),
            UserEvent::Open(link) => {
                self.show_window();
                if let Some(r) = self.running.as_mut() {
                    r.app.open_link(link);
                    r.window.request_redraw();
                }
            }
            UserEvent::Wake => {
                if let Some(r) = &self.running {
                    r.app.alerts.reconnect();
                }
            }
            UserEvent::Repaint => {
                if let Some(r) = &self.running {
                    r.window.request_redraw();
                }
            }
            // (about_to_wait, which runs after this, sets the wake-up.)
            UserEvent::RepaintAt(at) => {
                if let Some(r) = self.running.as_mut() {
                    r.repaint_at = Some(r.repaint_at.map_or(at, |t| t.min(at)));
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(r) = self.running.as_mut() else { return };
        let resp = r.egui_state.on_window_event(&r.window, &event);
        match event {
            WindowEvent::CloseRequested => {
                self.close_window(el);
                return;
            }
            WindowEvent::Resized(s) => {
                #[allow(clippy::let_unit_value)]
                let _ = r.gfx.resize([s.width, s.height]);
                // (Hidden in the tray counts as minimised.)
                let minimized = s.width == 0 || s.height == 0 || r.window.is_visible() == Some(false);
                App::set_hidden(r, minimized);
                r.window.request_redraw();
            }
            WindowEvent::Occluded(o) => App::set_hidden(r, o || r.window.is_visible() == Some(false)),
            WindowEvent::ModifiersChanged(m) => r.mods = m.state(),
            WindowEvent::KeyboardInput { event: ref k, .. } if k.state.is_pressed() => {
                use winit::keyboard::{Key, NamedKey};
                // (macOS: also ⌃⌘F, its usual full-screen keys.)
                let mods = r.mods;
                let mac_fs = cfg!(target_os = "macos") && mods.super_key() && mods.control_key() && k.logical_key == Key::Character("f".into());
                if k.logical_key == Key::Named(NamedKey::F11) || mac_fs {
                    let fs = if r.window.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) };
                    r.window.set_fullscreen(fs);
                }
                // ⌘W closes the window, as the close button does (later: this frame's input is still being taken in).
                if cfg!(target_os = "macos") && mods.super_key() && !mods.control_key() && k.logical_key == Key::Character("w".into()) {
                    let _ = self.proxy.send_event(UserEvent::Close);
                }
                // Esc leaves full screen first (when not in the player, where Esc also goes back).
                if k.logical_key == Key::Named(NamedKey::Escape) && r.window.fullscreen().is_some() && !r.app.in_player() {
                    r.window.set_fullscreen(None);
                }
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
                return;
            }
            _ => {}
        }
        if resp.repaint {
            r.window.request_redraw();
        }
    }

    /// macOS quits from its own menu (⌘Q) or at log-out without asking us first: save and close here too.
    fn exiting(&mut self, _el: &ActiveEventLoop) { self.close(); }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(r) = self.running.as_mut() else { return };
        let mut wake: Option<Instant> = r.repaint_at;
        if r.hidden_since.is_some() {
            // No frames while hidden: results (a sign-in, the notifications' state) are taken in once a second.
            r.app.background_tick();
            let at = Instant::now() + Duration::from_secs(1);
            wake = Some(wake.map_or(at, |w| w.min(at)));
        }
        if let Some(t) = r.hidden_since {
            if !r.backgrounded {
                if t.elapsed() >= BACKGROUND_GRACE {
                    r.backgrounded = true;
                    r.app.on_background();
                } else {
                    let at = t + BACKGROUND_GRACE;
                    wake = Some(wake.map_or(at, |w| w.min(at)));
                }
            }
        }
        if let Some((start, end)) = r.fps_test {
            let now = Instant::now();
            if now < start {
                wake = Some(wake.map_or(start, |w| w.min(start)));
            } else if now < end {
                if let Some(f) = r.fps.as_mut().filter(|_| r.fps_test_began.is_none()) {
                    f.note("test: frames back to back");
                }
                r.fps_test_began.get_or_insert(now);
                r.window.request_redraw();
            } else {
                r.fps_test = None;
                if let Some(f) = r.fps.as_mut() {
                    f.note("test done");
                }
            }
        }
        match r.repaint_at {
            Some(t) if t <= Instant::now() => {
                r.repaint_at = None;
                r.window.request_redraw();
            }
            _ => {}
        }
        match wake {
            Some(t) if t > Instant::now() => el.set_control_flow(ControlFlow::WaitUntil(t)),
            _ => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    let start_hidden = std::env::args().any(|a| a == "--tray");
    // One copy: a second launch shows the first one's window (unless it's Windows starting us again) and exits.
    // (Started by an update: wait for the old copy to quit first.)
    // (macOS: a second copy of the app bundle is never started; one run outside it just leaves.)
    if !updates::wait_for_old_copy(tray::claim_single_instance) {
        #[cfg(windows)]
        if !start_hidden {
            tray::show_other_instance();
        }
        return;
    }
    updates::after_start();
    // Before any window: the identity toasts and the taskbar go by.
    #[cfg(windows)]
    tray::register_app_id();
    if settings::Settings::load().start_with_windows() {
        // (Again each start: the exe may have moved.)
        tray::set_autostart(true);
    }
    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("event loop");
    tray::set_proxy(event_loop.create_proxy());
    // (macOS: the menu-bar icon comes with the window, once the application runs; it's always there.)
    #[cfg(windows)]
    tray::install();
    let start_hidden = start_hidden && (cfg!(target_os = "macos") || tray::installed());
    let mut app = App { proxy: event_loop.create_proxy(), running: None, start_hidden, maximize_on_show: false, closed: false };
    event_loop.run_app(&mut app).expect("run");
}
