//! A decoded picture, ready to draw: on Windows an NV12 texture (array slice) on the shared device, on macOS an NV12
//! Core Video pixel buffer.

use std::sync::Arc;

#[cfg(windows)]
use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2DARRAY;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::*;
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::Common::*;
#[cfg(windows)]
use windows::Win32::Media::MediaFoundation::IMFSample;

#[cfg(windows)]
use crate::util::SendCom;
#[cfg(target_os = "macos")]
pub(crate) use crate::vt::Surface;

/// YCbCr → RGB matrix of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Matrix {
    Bt601,
    #[default]
    Bt709,
    Bt2020,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ColorSpace {
    pub matrix: Matrix,
    /// Full (0-255) rather than limited (16-235) range.
    pub full_range: bool,
}

/// The YCbCr → RGB rows for a colour space (with the range expansion folded in): R = dot(row 0, (Y, Cb, Cr, 1)), …
pub(crate) fn matrix(c: ColorSpace) -> [[f32; 4]; 3] {
    let (kr, kb) = match c.matrix {
        Matrix::Bt601 => (0.299, 0.114),
        Matrix::Bt709 => (0.2126, 0.0722),
        Matrix::Bt2020 => (0.2627, 0.0593),
    };
    let kg = 1.0 - kr - kb;
    let (ys, yo, cs) = if c.full_range { (1.0, 0.0, 1.0) } else { (255.0 / 219.0, 16.0 / 255.0, 255.0 / 224.0) };
    let co = 128.0 / 255.0;
    let r_cr = 2.0 * (1.0 - kr) * cs;
    let b_cb = 2.0 * (1.0 - kb) * cs;
    let g_cb = 2.0 * kb * (1.0 - kb) / kg * cs;
    let g_cr = 2.0 * kr * (1.0 - kr) / kg * cs;
    let yoff = -ys * yo;
    [
        [ys, 0.0, r_cr, yoff - r_cr * co],
        [ys, -g_cb, -g_cr, yoff + (g_cb + g_cr) * co],
        [ys, b_cb, 0.0, yoff - b_cb * co],
    ]
    .map(|r| r.map(|v: f64| v as f32))
}

impl ColorSpace {
    /// From H.26x VUI `matrix_coeffs` (None: not signalled: BT.601 below 720 lines, else BT.709).
    pub fn from_vui(matrix_coeffs: Option<u8>, full_range: bool, height: u32) -> Self {
        let matrix = match matrix_coeffs {
            Some(1) => Matrix::Bt709,
            Some(5) | Some(6) => Matrix::Bt601,
            Some(9) | Some(10) => Matrix::Bt2020,
            _ => if height >= 720 { Matrix::Bt709 } else { Matrix::Bt601 },
        };
        ColorSpace { matrix, full_range }
    }
}

/// One NV12 picture in GPU memory: an array slice of a texture, with shader views of its two planes. Held by
/// the decoder (as a reference picture) and by frames (on screen); it's reused only once nobody holds it.
#[cfg(windows)]
pub struct Surface {
    pub(crate) texture: ID3D11Texture2D,
    pub(crate) slice: u32,
    pub(crate) srv_y: ID3D11ShaderResourceView,
    pub(crate) srv_uv: ID3D11ShaderResourceView,
    pub(crate) tex_width: u32,
    pub(crate) tex_height: u32,
    /// A Media Foundation sample whose texture this is: returns to the MFT's pool when dropped.
    pub(crate) _sample: Option<SendCom<IMFSample>>,
}

#[cfg(windows)]
impl Surface {
    /// Shader views of a texture's slice: R8 (luma) and R8G8 (chroma), as Texture2DArray views of one slice.
    pub(crate) fn views(device: &ID3D11Device, texture: &ID3D11Texture2D, slice: u32) -> windows::core::Result<(ID3D11ShaderResourceView, ID3D11ShaderResourceView)> {
        let mk = |format| -> windows::core::Result<ID3D11ShaderResourceView> {
            let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D11_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: 1, FirstArraySlice: slice, ArraySize: 1 },
                },
            };
            let mut srv = None;
            unsafe { device.CreateShaderResourceView(texture, Some(&desc), Some(&mut srv))? };
            srv.ok_or_else(|| crate::util::fail("no SRV"))
        };
        Ok((mk(DXGI_FORMAT_R8_UNORM)?, mk(DXGI_FORMAT_R8G8_UNORM)?))
    }

    pub(crate) fn new(device: &ID3D11Device, texture: ID3D11Texture2D, slice: u32, sample: Option<SendCom<IMFSample>>) -> windows::core::Result<Surface> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let (srv_y, srv_uv) = Self::views(device, &texture, slice)?;
        Ok(Surface { texture, slice, srv_y, srv_uv, tex_width: desc.Width, tex_height: desc.Height, _sample: sample })
    }

    /// A standalone NV12 texture that can be drawn (for copies out of decoders whose surfaces can't be).
    pub(crate) fn standalone(device: &ID3D11Device, width: u32, height: u32) -> windows::core::Result<Surface> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: (width + 1) & !1,
            Height: (height + 1) & !1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex))? };
        Self::new(device, tex.ok_or_else(|| crate::util::fail("no texture"))?, 0, None)
    }
}

/// A decoded picture, ready to draw with [`crate::VideoRenderer`]. Cheap to clone (`Arc`); while any clone
/// lives, its texture slice isn't overwritten.
#[derive(Clone)]
pub struct VideoFrame {
    pub(crate) surface: Arc<Surface>,
    /// Displayed size (after cropping).
    pub width: u32,
    pub height: u32,
    /// The picture's part of the texture, in texture-normalised coordinates: x0, y0, x1, y1.
    pub(crate) uv_rect: [f32; 4],
    pub color: ColorSpace,
    /// The stream's timestamp (ms).
    pub timestamp_ms: i64,
    /// When the decode was submitted ([`crate::now_ns`] clock).
    pub decode_start_ns: i64,
    /// When the GPU had finished decoding it (0 unless timing is measured, see [`crate::VideoDecoder::set_measure`]).
    pub decode_done_ns: i64,
    /// When it was handed to the screen (its due time on the pacer's clock, or later if decoding ran late).
    pub published_ns: i64,
    /// The decoder that made it.
    pub decoder: &'static str,
}

#[cfg(windows)]
impl VideoFrame {
    /// The NV12 texture and its array slice (for apps that draw it their own way).
    pub fn texture(&self) -> (&ID3D11Texture2D, u32) { (&self.surface.texture, self.surface.slice) }
    /// Luma (R8) and chroma (R8G8) shader views of the picture's slice, as Texture2DArray views of one slice.
    pub fn views(&self) -> (&ID3D11ShaderResourceView, &ID3D11ShaderResourceView) { (&self.surface.srv_y, &self.surface.srv_uv) }
    pub fn uv_rect(&self) -> [f32; 4] { self.uv_rect }
}

#[cfg(windows)]
impl VideoFrame {
    /// Copy the picture back to the CPU as tightly packed NV12 (width x height, then the interleaved chroma).
    /// Slow (waits for the GPU): for tests and snapshots only.
    pub fn read_nv12(&self, gpu: &crate::Gpu) -> windows::core::Result<Vec<u8>> {
        let s = &self.surface;
        let (tw, th) = (s.tex_width, s.tex_height);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: tw,
            Height: th,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe { gpu.device().CreateTexture2D(&desc, None, Some(&mut staging))? };
        let staging = staging.ok_or_else(|| crate::util::fail("no staging texture"))?;
        let ctx = gpu.context();
        let x0 = (self.uv_rect[0] * tw as f32).round() as usize;
        let y0 = (self.uv_rect[1] * th as f32).round() as usize;
        let (w, h) = (self.width as usize, self.height as usize);
        let mut out = vec![0u8; w * h * 3 / 2];
        unsafe {
            let _lock = gpu.lock();
            ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, &s.texture, s.slice, None);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let base = m.pData as *const u8;
            let pitch = m.RowPitch as usize;
            for y in 0..h {
                let src = base.add((y0 + y) * pitch + x0);
                std::ptr::copy_nonoverlapping(src, out.as_mut_ptr().add(y * w), w);
            }
            let uv = base.add(pitch * th as usize);
            for y in 0..h / 2 {
                let src = uv.add((y0 / 2 + y) * pitch + x0);
                std::ptr::copy_nonoverlapping(src, out.as_mut_ptr().add(w * h + y * w), w);
            }
            ctx.Unmap(&staging, 0);
        }
        Ok(out)
    }
}

/// Measures when a decoded picture is really in its texture: copies a 2x2 corner of it into a staging texture and
/// maps that, which waits for the decode (and the copy) to finish. Timing diagnostics only.
#[cfg(windows)]
pub(crate) struct ReadyProbe {
    staging: ID3D11Texture2D,
}

#[cfg(windows)]
impl ReadyProbe {
    pub(crate) fn new(device: &ID3D11Device) -> windows::core::Result<ReadyProbe> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 2,
            Height: 2,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut t = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut t))? };
        Ok(ReadyProbe { staging: t.ok_or_else(|| crate::util::fail("no staging texture"))? })
    }

    /// Wait until `slice` of `texture` is written; returns that moment ([`crate::now_ns`]), 0 on failure.
    pub(crate) fn wait(&self, gpu: &crate::Gpu, texture: &ID3D11Texture2D, slice: u32) -> i64 {
        let ctx = gpu.context();
        let bx = D3D11_BOX { left: 0, top: 0, front: 0, right: 2, bottom: 2, back: 1 };
        unsafe {
            {
                let _l = gpu.lock();
                ctx.CopySubresourceRegion(&self.staging, 0, 0, 0, 0, texture, slice, Some(&bx));
            }
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_err() {
                return 0;
            }
            let t = crate::util::now_ns();
            ctx.Unmap(&self.staging, 0);
            t
        }
    }
}
