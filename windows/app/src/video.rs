//! The decoded video in the UI (Android's VideoSurface.kt): fitted into the space given, one lens of a dual-lens
//! camera ("wide" top / "ptz" bottom) or both (stacked, or side by side when that's clearly larger), mouse-wheel zoom
//! (up to 8×, around the cursor) and drag to pan. The picture is drawn in place by eufy-media's renderer from an egui
//! paint callback: the newest frame, straight from its GPU texture (on macOS, from the view's textures, which take
//! each new picture's planes once).

use std::sync::{Arc, Mutex};

use egui::{Pos2, Rect, Sense, Ui, Vec2};
use eufy_media::{Rect as VRect, StreamPlayer, VideoRenderer};
#[cfg(windows)]
use eufy_media::VideoFrame;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext;

#[cfg(windows)]
use crate::painter::{CustomPaint, VideoCallback};

/// One draw: the part of the frame (0..1) and where it goes, as fractions of the callback's rect.
#[derive(Clone, Copy)]
struct Draw {
    src: VRect,
    dst: [f32; 4],
}

/// Holds the last frame drawn until a newer one is (its texture mustn't be reused while the GPU may still read it).
/// On macOS: the view's own textures, which hold a copy of the picture.
pub struct Surface {
    player: StreamPlayer,
    renderer: Arc<VideoRenderer>,
    #[cfg(windows)]
    last: Mutex<Option<VideoFrame>>,
    #[cfg(target_os = "macos")]
    target: Mutex<eufy_media::VideoTarget>,
}

struct Paint {
    surface: Arc<Surface>,
    draws: Vec<Draw>,
    /// The callback's rectangle (points).
    #[cfg(target_os = "macos")]
    rect: Rect,
}

// SAFETY: the renderer's COM objects are used only on the UI thread (the painter calls this from there); the D3D11
// device is multithread-protected.
#[cfg(windows)]
unsafe impl Send for Paint {}
#[cfg(windows)]
unsafe impl Sync for Paint {}

#[cfg(target_os = "macos")]
impl egui_wgpu::CallbackTrait for Paint {
    fn prepare(
        &self,
        device: &egui_wgpu::wgpu::Device,
        queue: &egui_wgpu::wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut egui_wgpu::wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
        let frame = self.surface.player.latest_frame();
        let (ppp, r) = (screen.pixels_per_point, self.rect);
        let draws: Vec<(VRect, VRect)> = self
            .draws
            .iter()
            .map(|d| {
                let at = |fx: f32, fy: f32| ((r.left() + fx * r.width()) * ppp, (r.top() + fy * r.height()) * ppp);
                let ((x0, y0), (x1, y1)) = (at(d.dst[0], d.dst[1]), at(d.dst[2], d.dst[3]));
                (d.src, VRect::new(x0, y0, x1, y1))
            })
            .collect();
        self.surface.target.lock().unwrap().prepare(&self.surface.renderer, device, queue, frame.as_ref(), &draws, screen.size_in_pixels);
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut egui_wgpu::wgpu::RenderPass<'static>, _resources: &egui_wgpu::CallbackResources) {
        self.surface.target.lock().unwrap().paint(&self.surface.renderer, pass, info.screen_size_px);
    }
}

#[cfg(windows)]
impl CustomPaint for Paint {
    fn paint(&self, ctx: &ID3D11DeviceContext, rect_px: [f32; 4], clip_px: [f32; 4], target_px: [f32; 2]) {
        let Some(frame) = self.surface.player.latest_frame() else { return };
        let target = (target_px[0] as u32, target_px[1] as u32);
        let clip = VRect::new(clip_px[0], clip_px[1], clip_px[2], clip_px[3]);
        for d in &self.draws {
            let dst = VRect::new(rect_px[0] + d.dst[0] * rect_px[2], rect_px[1] + d.dst[1] * rect_px[3], rect_px[0] + d.dst[2] * rect_px[2], rect_px[1] + d.dst[3] * rect_px[3]);
            self.surface.renderer.draw(ctx, &frame, d.src, dst, target, Some(clip));
        }
        *self.surface.last.lock().unwrap() = Some(frame);
    }
}

/// What a frame of the video view reports back.
pub struct ViewOut {
    pub response: egui::Response,
    /// The fitted picture, unzoomed (points).
    pub picture: Rect,
    /// The wide lens on screen (points), when it's shown.
    pub wide: Option<Rect>,
    /// Inside `wide`, a part that isn't the wide lens (the PTZ inset of a picture-in-picture): no aiming there.
    pub wide_hole: Option<Rect>,
}

/// Both lenses stacked in one frame (wide over PTZ): what a dual-lens camera sends for "both" and its recordings.
pub fn stacked(vw: u32, vh: u32) -> bool { vw > 0 && vh as f32 > vw as f32 * 0.9 }

/// The part of a stacked frame a lens choice shows: "wide" (top), "ptz" (bottom) or "both" (picture-in-picture
/// choices included: a stacked frame is both lenses whatever was asked for).
pub fn stacked_view(lens: &str) -> &'static str {
    match lens { "wide" => "wide", "ptz" => "ptz", _ => "both" }
}

/// Where the wide lens is in a frame, as fractions (x0, y0, x1, y1), plus the inset that isn't it (PiP), or None when
/// it isn't in view. A frame that isn't stacked is what the camera sent for the lens asked for (live).
pub fn wide_region(vw: u32, vh: u32, lens: &str) -> Option<((f32, f32, f32, f32), Option<(f32, f32, f32, f32)>)> {
    if vw == 0 || vh == 0 { return None; }
    if stacked(vw, vh) {
        return match stacked_view(lens) { "ptz" => None, "wide" => Some(((0.0, 0.0, 1.0, 1.0), None)), _ => Some(((0.0, 0.0, 1.0, 0.5), None)) };
    }
    match lens {
        "wide" => Some(((0.0, 0.0, 1.0, 1.0), None)),
        "pip" => Some(((0.0, 0.0, 1.0, 1.0), Some(eufy_core::Lens::PIP_INSET))),
        // PTZ alone, the PTZ-main picture-in-picture (where its wide inset sits isn't measured), or a single-lens
        // picture whose lens isn't known.
        _ => None,
    }
}

/// The PTZ lens is in view (its zoom control makes sense).
pub fn ptz_visible(vw: u32, vh: u32, lens: &str) -> bool {
    if vw == 0 || vh == 0 { return false; }
    if stacked(vw, vh) { stacked_view(lens) != "wide" } else { matches!(lens, "ptz" | "pip" | "pipptz") }
}

pub struct VideoView {
    surface: Arc<Surface>,
    zoom: f32,
    /// The zoomed picture's top-left in the view (points).
    tx: f32,
    ty: f32,
    key: (String, u32, u32),
}

impl VideoView {
    pub fn new(player: StreamPlayer, renderer: Arc<VideoRenderer>) -> VideoView {
        #[cfg(windows)]
        let surface = Surface { player, renderer, last: Mutex::new(None) };
        #[cfg(target_os = "macos")]
        let surface = Surface { player, renderer, target: Mutex::new(eufy_media::VideoTarget::new()) };
        VideoView { surface: Arc::new(surface), zoom: 1.0, tx: 0.0, ty: 0.0, key: (String::new(), 0, 0) }
    }

    pub fn zoomed(&self) -> bool { self.zoom > 1.001 }
    pub fn reset_zoom(&mut self) { self.zoom = 1.0; }

    /// Lay out and draw the video in `rect`. `vw`/`vh`: the stream's frame size (0 before the first frame).
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, vw: u32, vh: u32, lens: &str, interact: bool) -> ViewOut {
        let response = ui.interact(rect, ui.scope_id().with("video"), if interact { Sense::click_and_drag() } else { Sense::hover() });
        ui.painter().rect_filled(rect, 0, egui::Color32::BLACK);
        let dual = stacked(vw, vh);
        // A stacked frame is cropped by the lens chosen; any other frame is shown whole (the camera already sent the
        // one lens, or the picture-in-picture, asked for).
        let view = if dual { stacked_view(lens) } else { "both" };
        let shown_h = if dual && view != "both" { vh as f32 / 2.0 } else { vh as f32 };
        let stacked_aspect = if vw > 0 && vh > 0 { vw as f32 / shown_h } else { 16.0 / 9.0 };
        let (mw, mh) = (rect.width(), rect.height());
        let split_aspect = if vw > 0 && vh > 0 { 2.0 * vw as f32 / (vh as f32 / 2.0) } else { stacked_aspect };
        let fit_area = |a: f32| {
            let w = mw.min(mh * a);
            w * (w / a)
        };
        let split = dual && view == "both" && fit_area(split_aspect) > fit_area(stacked_aspect) * 1.2;
        let aspect = if split { split_aspect } else { stacked_aspect };
        let bw = mw.min(mh * aspect);
        let bh = bw / aspect;
        let bx = (mw - bw) / 2.0;
        let by = (mh - bh) / 2.0;
        let key = (view.to_string(), vw, vh);
        if key != self.key || split {
            if key != self.key {
                self.key = key;
            }
            if split || self.key.1 != vw {
                self.zoom = 1.0;
            }
        }
        if split {
            self.zoom = 1.0;
        }
        let clamp_x = |z: f32, v: f32| {
            let w = bw * z;
            if w <= mw { (mw - w) / 2.0 } else { v.clamp(mw - w, 0.0) }
        };
        let clamp_y = |z: f32, v: f32| {
            let h = bh * z;
            if h <= mh { (mh - h) / 2.0 } else { v.clamp(mh - h, 0.0) }
        };
        if self.zoom <= 1.0 {
            self.tx = bx;
            self.ty = by;
        }
        // Wheel zoom around the cursor; drag to pan when zoomed.
        if interact && !split && vw > 0 && response.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let f = if pinch != 1.0 { pinch } else if scroll != 0.0 { (scroll / (7.5 * crate::wheel::POINTS_PER_NOTCH)).exp() } else { 1.0 };
            if f != 1.0 {
                let nz = (self.zoom * f).clamp(1.0, 8.0);
                if let Some(p) = response.hover_pos() {
                    let (px, py) = (p.x - rect.left(), p.y - rect.top());
                    // Keep the point under the cursor where it is.
                    let ux = (px - self.tx) / (bw * self.zoom);
                    let uy = (py - self.ty) / (bh * self.zoom);
                    self.tx = px - ux * bw * nz;
                    self.ty = py - uy * bh * nz;
                }
                self.zoom = nz;
            }
        }
        if interact && self.zoom > 1.0 && response.dragged() {
            let d = response.drag_delta();
            self.tx += d.x;
            self.ty += d.y;
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if interact && self.zoom > 1.0 && response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        self.tx = clamp_x(self.zoom, self.tx);
        self.ty = clamp_y(self.zoom, self.ty);
        let pw = bw * self.zoom;
        let ph = bh * self.zoom;
        let pic = Rect::from_min_size(Pos2::new(rect.left() + self.tx, rect.top() + self.ty), Vec2::new(pw, ph));
        // The draws.
        let frac = |r: Rect| [(r.left() - rect.left()) / mw, (r.top() - rect.top()) / mh, (r.right() - rect.left()) / mw, (r.bottom() - rect.top()) / mh];
        let mut draws = Vec::new();
        let mut wide = None;
        let mut wide_hole = None;
        if vw > 0 {
            if split {
                let l = Rect::from_min_size(pic.min, Vec2::new(pw / 2.0, ph));
                let r = Rect::from_min_size(Pos2::new(pic.left() + pw / 2.0, pic.top()), Vec2::new(pw / 2.0, ph));
                draws.push(Draw { src: VRect::TOP, dst: frac(l) });
                draws.push(Draw { src: VRect::BOTTOM, dst: frac(r) });
                wide = Some(l);
            } else {
                let src = if view == "wide" { VRect::TOP } else if view == "ptz" { VRect::BOTTOM } else { VRect::FULL };
                draws.push(Draw { src, dst: frac(pic) });
                // (A stacked frame cropped to one lens: that lens fills the picture.)
                let at = |f: (f32, f32, f32, f32)| Rect::from_min_max(Pos2::new(pic.left() + f.0 * pw, pic.top() + f.1 * ph), Pos2::new(pic.left() + f.2 * pw, pic.top() + f.3 * ph));
                if let Some((w, hole)) = wide_region(vw, vh, lens) {
                    wide = Some(at(w));
                    wide_hole = hole.map(at);
                }
            }
            #[cfg(windows)]
            let cb = egui::PaintCallback { rect, callback: Arc::new(VideoCallback(Arc::new(Paint { surface: self.surface.clone(), draws }))) };
            #[cfg(target_os = "macos")]
            let cb = egui_wgpu::Callback::new_paint_callback(rect, Paint { surface: self.surface.clone(), draws, rect });
            ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).add(cb);
        }
        let picture = Rect::from_min_size(Pos2::new(rect.left() + bx, rect.top() + by), Vec2::new(bw, bh));
        ViewOut { response, picture, wide, wide_hole }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_regions() {
        // Stacked (both lenses): cropped by the choice; PiP choices show both.
        assert_eq!(wide_region(1280, 1440, "both"), Some(((0.0, 0.0, 1.0, 0.5), None)));
        assert_eq!(wide_region(1280, 1440, "pip"), Some(((0.0, 0.0, 1.0, 0.5), None)));
        assert_eq!(wide_region(2688, 3040, "wide"), Some(((0.0, 0.0, 1.0, 1.0), None)));
        assert_eq!(wide_region(1280, 1440, "ptz"), None);
        // One lens / PiP sent by the camera: the whole frame.
        assert_eq!(wide_region(1280, 720, "wide"), Some(((0.0, 0.0, 1.0, 1.0), None)));
        assert_eq!(wide_region(1280, 720, "pip"), Some(((0.0, 0.0, 1.0, 1.0), Some((0.65, 0.65, 1.0, 1.0)))));
        assert_eq!(wide_region(1280, 720, "ptz"), None);
        assert_eq!(wide_region(1280, 720, "pipptz"), None);
        assert_eq!(wide_region(1280, 720, "both"), None);
        assert_eq!(wide_region(0, 0, "wide"), None);
        assert!(ptz_visible(1280, 1440, "both") && !ptz_visible(1280, 1440, "wide") && ptz_visible(1280, 1440, "pipptz"));
        assert!(!ptz_visible(1280, 720, "wide") && ptz_visible(1280, 720, "pip") && ptz_visible(1280, 720, "ptz") && !ptz_visible(1280, 720, "both"));
    }
}
