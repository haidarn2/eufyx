//! eufyX for Windows: a native app (no runtime). One Direct3D 11 device draws the UI (egui, our own painter) and the
//! video (decoded on the GPU into textures on the same device by eufy-media), so a frame never leaves the GPU.
//!
//! Redraws happen only on input, a background result, an animation, or a new video frame: idle, it does nothing.
#![windows_subsystem = "windows"]
#![allow(dead_code)]

mod app;
mod cache;
mod camera;
mod capture;
mod countries;
mod dialog;
mod event_edit;
mod events;
mod files;
mod gfx;
mod grid;
mod homebase;
mod home;
mod icons;
mod jpeg;
mod lock_page;
mod model;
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
mod util;
mod video;
mod widgets;

use std::sync::Arc;
use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Fullscreen, Window, WindowId};

/// Wakes the UI from other threads (a new video frame, a backend answer).
#[derive(Debug, Clone, Copy)]
pub enum UserEvent {
    Repaint,
    /// A frame is wanted by this time (egui's delayed repaints: a timer, a tooltip, the text cursor).
    RepaintAt(Instant),
}

/// How long the window may be minimised before streams and HomeBase sessions are dropped (as on Android).
const BACKGROUND_GRACE: Duration = Duration::from_secs(3);

struct Running {
    window: Arc<Window>,
    gfx: gfx::Gfx,
    painter: painter::Painter,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    app: app::App,
    repaint_at: Option<Instant>,
    hidden_since: Option<Instant>,
    backgrounded: bool,
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    running: Option<Running>,
}

impl App {
    fn redraw(&mut self) {
        let Some(r) = self.running.as_mut() else { return };
        if r.gfx.size[0] == 0 || r.gfx.size[1] == 0 {
            return;
        }
        let raw = r.egui_state.take_egui_input(&r.window);
        let app = &mut r.app;
        let out = r.egui_ctx.run_ui(raw, |root| app.ui(root));
        r.egui_state.handle_platform_output(&r.window, out.platform_output);
        let ppp = out.pixels_per_point;
        let mut textures = out.textures_delta;
        let prims = r.egui_ctx.tessellate(out.shapes, ppp);
        let bg = theme::BG.to_normalized_gamma_f32();
        r.gfx.begin(bg);
        r.painter.update_textures(&r.gfx.ctx, &textures);
        if let Err(e) = r.painter.paint(&r.gfx.ctx, r.gfx.size, ppp, &prims) {
            eprintln!("paint: {e}");
        }
        r.gfx.present(true);
        r.painter.free_textures(&textures);
        textures.clear();
        // egui asks for the next frame after a delay (animations, timers), or not at all (idle: no work).
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::MAX);
        r.repaint_at = if delay == Duration::ZERO { None } else { Instant::now().checked_add(delay) };
        if delay == Duration::ZERO {
            r.window.request_redraw();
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
        use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
        let icon = |px: u32| winit::window::Icon::from_resource(1, Some(winit::dpi::PhysicalSize::new(px, px))).ok();
        let attrs = Window::default_attributes()
            .with_window_icon(icon(32))
            .with_taskbar_icon(icon(256))
            .with_title("eufyX")
            .with_theme(Some(winit::window::Theme::Dark))
            .with_inner_size(winit::dpi::LogicalSize::new(w.max(480.0), h.max(360.0)))
            .with_min_inner_size(winit::dpi::LogicalSize::new(480.0, 360.0))
            .with_maximized(max);
        let window = Arc::new(el.create_window(attrs).expect("window"));
        let hwnd = match window.window_handle().expect("handle").as_raw() {
            RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as _),
            _ => unreachable!(),
        };
        let size = window.inner_size();
        // One device for UI and video: the media crate's (hardware, video support, multithread protected).
        let gpu = eufy_media::Gpu::new().expect("Direct3D 11 device");
        let gfx = gfx::Gfx::new(hwnd, gpu.device().clone(), gpu.context().clone(), [size.width, size.height]).expect("swap chain");
        let painter = painter::Painter::new(gpu.device()).expect("painter");
        let renderer = Arc::new(eufy_media::VideoRenderer::new(gpu.device()).expect("video renderer"));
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
        self.running = Some(Running { window, gfx, painter, egui_ctx, egui_state, app, repaint_at: None, hidden_since: None, backgrounded: false });
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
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
                let scale = r.window.scale_factor();
                let s = r.window.inner_size().to_logical::<f64>(scale);
                let max = r.window.is_maximized();
                if r.window.fullscreen().is_none() {
                    r.app.model.settings.set_window(s.width, s.height, max);
                }
                r.app.close();
                // Let the settings writer finish.
                std::thread::sleep(Duration::from_millis(50));
                el.exit();
            }
            WindowEvent::Resized(s) => {
                let _ = r.gfx.resize([s.width, s.height]);
                let minimized = s.width == 0 || s.height == 0;
                App::set_hidden(r, minimized);
                r.window.request_redraw();
            }
            WindowEvent::Occluded(o) => App::set_hidden(r, o),
            WindowEvent::KeyboardInput { event: ref k, .. } if k.state.is_pressed() => {
                use winit::keyboard::{Key, NamedKey};
                if k.logical_key == Key::Named(NamedKey::F11) {
                    let fs = if r.window.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) };
                    r.window.set_fullscreen(fs);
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

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(r) = self.running.as_mut() else { return };
        let mut wake: Option<Instant> = r.repaint_at;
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
    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("event loop");
    let mut app = App { proxy: event_loop.create_proxy(), running: None };
    event_loop.run_app(&mut app).expect("run");
}
