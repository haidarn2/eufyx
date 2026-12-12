//! The window's drawing on macOS: wgpu on Metal, egui drawn by egui-wgpu, the video by eufy-media's renderer from
//! egui paint callbacks (see `video.rs`) in the same render pass. Presented in step with the display (FIFO), at most
//! two frames queued.

use std::sync::Arc;

use egui::{ClippedPrimitive, TexturesDelta};
use egui_wgpu::wgpu;
use winit::window::Window;

pub struct Gfx {
    pub size: [u32; 2],
    surface: wgpu::Surface<'static>,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: egui_wgpu::Renderer,
    /// The video's pipeline (one per device; the views keep their own textures).
    pub video: Arc<eufy_media::VideoRenderer>,
    /// The frame being drawn, between [`Gfx::begin`] and [`Gfx::paint`].
    frame: Option<wgpu::SurfaceTexture>,
    clear: wgpu::Color,
}

impl Gfx {
    pub fn new(window: Arc<Window>, size: [u32; 2]) -> Result<Gfx, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::METAL, ..wgpu::InstanceDescriptor::new_without_display_handle() });
        let surface = instance.create_surface(window).map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("eufyX"), ..Default::default() })).map_err(|e| e.to_string())?;
        let caps = surface.get_capabilities(&adapter);
        // A plain (not sRGB) target: egui's colours are gamma-space already, as on Windows.
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).or(caps.formats.first().copied()).ok_or("no surface format")?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size[0].max(1),
            height: size[1].max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
        };
        surface.configure(&device, &config);
        let renderer = egui_wgpu::Renderer::new(&device, format, egui_wgpu::RendererOptions::default());
        let video = Arc::new(eufy_media::VideoRenderer::new(&device, format));
        Ok(Gfx { size, surface, device, queue, config, renderer, video, frame: None, clear: wgpu::Color::BLACK })
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        if size == self.size || size[0] == 0 || size[1] == 0 {
            return;
        }
        self.size = size;
        self.config.width = size[0];
        self.config.height = size[1];
        self.surface.configure(&self.device, &self.config);
    }

    /// Wait for a drawable (at most about one refresh), to be cleared to `clear` and drawn by [`Gfx::paint`].
    pub fn begin(&mut self, clear: [f32; 4]) {
        self.clear = wgpu::Color { r: clear[0] as f64, g: clear[1] as f64, b: clear[2] as f64, a: clear[3] as f64 };
        self.frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
            // (Resized, or the window moved to another display: set up again; the next frame draws.)
            _ => {
                self.surface.configure(&self.device, &self.config);
                None
            }
        };
    }

    /// Draw egui's output (textures first) and present.
    pub fn paint(&mut self, textures: &TexturesDelta, prims: &[ClippedPrimitive], pixels_per_point: f32) {
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.renderer.update_texture(&self.device, &self.queue, *id, delta);
            }
        }
        if let Some(frame) = self.frame.take() {
            let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: self.size, pixels_per_point };
            let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("egui") });
            let mut cmds = self.renderer.update_buffers(&self.device, &self.queue, &mut encoder, prims, &screen);
            let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
            {
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(self.clear), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                self.renderer.render(&mut pass.forget_lifetime(), prims, &screen);
            }
            cmds.push(encoder.finish());
            self.queue.submit(cmds);
            self.queue.present(frame);
        }
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
    }
}
