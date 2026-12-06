//! eufyX for Windows: a native app (no runtime). One Direct3D 11 device draws the UI (egui, our own painter) and the
//! video (decoded on the GPU by Media Foundation into textures on the same device), so a frame never leaves the GPU.
#![windows_subsystem = "windows"]

mod gfx;
mod painter;
mod theme;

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
}

struct Running {
    window: Arc<Window>,
    gfx: gfx::Gfx,
    painter: painter::Painter,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    repaint_at: Option<Instant>,
    frames: u64,
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    running: Option<Running>,
}

impl App {
    fn redraw(&mut self) {
        let Some(r) = self.running.as_mut() else { return };
        let raw = r.egui_state.take_egui_input(&r.window);
        let out = r.egui_ctx.run_ui(raw, |root| ui(root));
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
        r.frames += 1;
        // egui asks for the next frame after a delay (animations, timers), or not at all (idle: no work).
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::MAX);
        r.repaint_at = if delay == Duration::ZERO { None } else { Instant::now().checked_add(delay) };
        if delay == Duration::ZERO {
            r.window.request_redraw();
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("eufyX")
            .with_theme(Some(winit::window::Theme::Dark))
            .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(winit::dpi::LogicalSize::new(480.0, 360.0));
        let window = Arc::new(el.create_window(attrs).expect("window"));
        let hwnd = match window.window_handle().expect("handle").as_raw() {
            RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as _),
            _ => unreachable!(),
        };
        let size = window.inner_size();
        let (device, ctx) = gfx::create_device().expect("Direct3D 11 device");
        let gfx = gfx::Gfx::new(hwnd, device.clone(), ctx, [size.width, size.height]).expect("swap chain");
        let painter = painter::Painter::new(&device).expect("painter");
        let egui_ctx = egui::Context::default();
        theme::apply(&egui_ctx);
        let proxy = self.proxy.clone();
        egui_ctx.set_request_repaint_callback(move |_| {
            let _ = proxy.send_event(UserEvent::Repaint);
        });
        let egui_state = egui_winit::State::new(egui_ctx.clone(), egui::ViewportId::ROOT, &window, Some(window.scale_factor() as f32), None, None);
        window.request_redraw();
        self.running = Some(Running { window, gfx, painter, egui_ctx, egui_state, repaint_at: None, frames: 0 });
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::Repaint => {
                if let Some(r) = &self.running {
                    r.window.request_redraw();
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(r) = self.running.as_mut() else { return };
        let resp = r.egui_state.on_window_event(&r.window, &event);
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => {
                let _ = r.gfx.resize([s.width, s.height]);
                r.window.request_redraw();
            }
            WindowEvent::KeyboardInput { event: ref k, .. } if k.state.is_pressed() => {
                use winit::keyboard::{Key, NamedKey};
                if k.logical_key == Key::Named(NamedKey::F11) {
                    let fs = if r.window.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) };
                    r.window.set_fullscreen(fs);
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
        match self.running.as_ref().and_then(|r| r.repaint_at) {
            Some(t) if t <= Instant::now() => {
                self.running.as_mut().unwrap().repaint_at = None;
                self.running.as_ref().unwrap().window.request_redraw();
                el.set_control_flow(ControlFlow::Wait);
            }
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn ui(root: &mut egui::Ui) {
    egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG).inner_margin(24.0)).show(root, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("eufy").font(theme::semibold(22.0)));
            ui.add_space(-10.0);
            ui.label(egui::RichText::new("X").font(theme::semibold(22.0)).color(theme::ACCENT));
        });
        ui.add_space(12.0);
        ui.label(egui::RichText::new("Native Windows build: renderer up.").color(theme::MUTED));
    });
}

fn main() {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("event loop");
    let mut app = App { proxy: event_loop.create_proxy(), running: None };
    event_loop.run_app(&mut app).expect("run");
}
