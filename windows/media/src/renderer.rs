//! Draws a decoded NV12 frame into the app's current render target: NV12 → RGB in a pixel shader (BT.601/709/2020,
//! limited or full range as the stream signals), a source rectangle in normalised frame coordinates (one lens,
//! pan/zoom) and a destination rectangle in pixels. One draw of 4 vertices, no vertex buffer.

use windows::core::{s, Interface, Result, PCSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;

use crate::frame::{ColorSpace, Matrix, VideoFrame};
use crate::util::fail;

/// A rectangle: x0, y0 (top left) to x1, y1 (bottom right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    /// The whole frame (as a source rectangle).
    pub const FULL: Rect = Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 };
    /// The top / bottom half of a frame: the S4's two lenses stacked in one picture.
    pub const TOP: Rect = Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 0.5 };
    pub const BOTTOM: Rect = Rect { x0: 0.0, y0: 0.5, x1: 1.0, y1: 1.0 };

    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect { Rect { x0, y0, x1, y1 } }
    pub fn width(&self) -> f32 { self.x1 - self.x0 }
    pub fn height(&self) -> f32 { self.y1 - self.y0 }

    /// The largest rectangle of aspect `w:h` centred in `self` (letterboxing).
    pub fn fit(&self, w: f32, h: f32) -> Rect {
        if w <= 0.0 || h <= 0.0 { return *self; }
        let s = (self.width() / w).min(self.height() / h);
        let (fw, fh) = (w * s, h * s);
        let x = self.x0 + (self.width() - fw) / 2.0;
        let y = self.y0 + (self.height() - fh) / 2.0;
        Rect { x0: x, y0: y, x1: x + fw, y1: y + fh }
    }
}

const HLSL: &str = r#"
cbuffer C : register(b0) {
    float4 dst;     // destination in NDC: x0, y0, x1, y1
    float4 src;     // source in texture coordinates
    float4 clampY;  // where luma may be sampled (inside the picture, half a texel in)
    float4 clampC;  // the same for chroma
    float4 m0;      // R = dot(m0, (Y, Cb, Cr, 1))
    float4 m1;      // G
    float4 m2;      // B
};
struct VO { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VO vs(uint id : SV_VertexID) {
    float2 t = float2(id & 1, id >> 1);
    VO o;
    o.pos = float4(lerp(dst.x, dst.z, t.x), lerp(dst.y, dst.w, t.y), 0, 1);
    o.uv = float2(lerp(src.x, src.z, t.x), lerp(src.y, src.w, t.y));
    return o;
}
Texture2DArray<float> texY : register(t0);
Texture2DArray<float2> texC : register(t1);
SamplerState samp : register(s0);
float4 ps(VO i) : SV_Target {
    float y = texY.Sample(samp, float3(clamp(i.uv, clampY.xy, clampY.zw), 0));
    float2 c = texC.Sample(samp, float3(clamp(i.uv, clampC.xy, clampC.zw), 0));
    float4 v = float4(y, c, 1);
    return float4(saturate(dot(m0, v)), saturate(dot(m1, v)), saturate(dot(m2, v)), 1);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    dst: [f32; 4],
    src: [f32; 4],
    clamp_y: [f32; 4],
    clamp_c: [f32; 4],
    m: [[f32; 4]; 3],
}

/// The YCbCr → RGB rows for a colour space (with the range expansion folded in).
fn matrix(c: ColorSpace) -> [[f32; 4]; 3] {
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

/// Draws [`VideoFrame`]s. Make one per device (cheap to keep; shaders are compiled once in `new`).
pub struct VideoRenderer {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    rs: ID3D11RasterizerState,
    rs_scissor: ID3D11RasterizerState,
    blend: ID3D11BlendState,
    depth: ID3D11DepthStencilState,
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code = None;
    let mut errors = None;
    let r = unsafe {
        D3DCompile(HLSL.as_ptr() as _, HLSL.len(), s!("nv12.hlsl"), None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut errors))
    };
    if let Err(e) = r {
        let msg = errors
            .map(|b| unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())).into_owned() })
            .unwrap_or_default();
        return Err(fail(format!("shader compile failed: {e} {msg}")));
    }
    let b = code.ok_or_else(|| fail("no shader code"))?;
    Ok(unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec() })
}

impl VideoRenderer {
    pub fn new(device: &ID3D11Device) -> Result<VideoRenderer> {
        let vsb = compile(s!("vs"), s!("vs_4_0"))?;
        let psb = compile(s!("ps"), s!("ps_4_0"))?;
        unsafe {
            let mut vs = None;
            device.CreateVertexShader(&vsb, None, Some(&mut vs))?;
            let mut ps = None;
            device.CreatePixelShader(&psb, None, Some(&mut ps))?;
            let mut cb = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Constants>() as u32,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    MiscFlags: 0,
                    StructureByteStride: 0,
                },
                None,
                Some(&mut cb),
            )?;
            let mut sampler = None;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            let mut rd = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() };
            let mut rs = None;
            device.CreateRasterizerState(&rd, Some(&mut rs))?;
            rd.ScissorEnable = true.into();
            let mut rs_scissor = None;
            device.CreateRasterizerState(&rd, Some(&mut rs_scissor))?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let mut blend = None;
            device.CreateBlendState(&bd, Some(&mut blend))?;
            let mut depth = None;
            device.CreateDepthStencilState(&D3D11_DEPTH_STENCIL_DESC { DepthEnable: false.into(), StencilEnable: false.into(), ..Default::default() }, Some(&mut depth))?;
            Ok(VideoRenderer {
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                cb: cb.unwrap(),
                sampler: sampler.unwrap(),
                rs: rs.unwrap(),
                rs_scissor: rs_scissor.unwrap(),
                blend: blend.unwrap(),
                depth: depth.unwrap(),
            })
        }
    }

    /// Draw `src` (normalised frame coordinates, 0..1 over the displayed picture) of `frame` into `dst` (pixels)
    /// of the render target bound on `ctx`, which is `target` pixels in size. `clip` (pixels) limits drawing
    /// (scissor). Any part of `dst` outside the target is simply clipped.
    ///
    /// Sets its own pipeline state (shaders, input assembler, rasterizer, blend, depth, viewport, scissor,
    /// slots VS/PS b0, PS t0-t1 and s0) and leaves it set, except the shader resources, which it unbinds; the
    /// render target itself isn't touched. The target view must be non-sRGB (video is already gamma encoded).
    pub fn draw(&self, ctx: &ID3D11DeviceContext, frame: &VideoFrame, src: Rect, dst: Rect, target: (u32, u32), clip: Option<Rect>) {
        let (tw, th) = (target.0.max(1) as f32, target.1.max(1) as f32);
        let uv = frame.uv_rect;
        let (uw, uh) = (uv[2] - uv[0], uv[3] - uv[1]);
        let tex_w = frame.surface.tex_width.max(1) as f32;
        let tex_h = frame.surface.tex_height.max(1) as f32;
        let (hx, hy) = (0.5 / tex_w, 0.5 / tex_h);
        let c = Constants {
            dst: [dst.x0 / tw * 2.0 - 1.0, 1.0 - dst.y0 / th * 2.0, dst.x1 / tw * 2.0 - 1.0, 1.0 - dst.y1 / th * 2.0],
            src: [uv[0] + src.x0 * uw, uv[1] + src.y0 * uh, uv[0] + src.x1 * uw, uv[1] + src.y1 * uh],
            clamp_y: [uv[0] + hx, uv[1] + hy, uv[2] - hx, uv[3] - hy],
            clamp_c: [uv[0] + 2.0 * hx, uv[1] + 2.0 * hy, uv[2] - 2.0 * hx, uv[3] - 2.0 * hy],
            m: matrix(frame.color),
        };
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if ctx.Map(&self.cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_err() {
                return;
            }
            std::ptr::write(mapped.pData as *mut Constants, c);
            ctx.Unmap(&self.cb, 0);

            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.VSSetShader(&self.vs, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(frame.surface.srv_y.clone()), Some(frame.surface.srv_uv.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: tw, Height: th, MinDepth: 0.0, MaxDepth: 1.0 }]));
            match clip {
                Some(r) => {
                    ctx.RSSetState(&self.rs_scissor);
                    ctx.RSSetScissorRects(Some(&[RECT { left: r.x0.floor() as i32, top: r.y0.floor() as i32, right: r.x1.ceil() as i32, bottom: r.y1.ceil() as i32 }]));
                }
                None => ctx.RSSetState(&self.rs),
            }
            ctx.OMSetBlendState(&self.blend, None, 0xffff_ffff);
            ctx.OMSetDepthStencilState(&self.depth, 0);
            ctx.Draw(4, 0);
            ctx.PSSetShaderResources(0, Some(&[None, None]));
        }
    }
}

// The interfaces are free-threaded (device children); drawing still happens on one thread at a time.
unsafe impl Send for VideoRenderer {}
unsafe impl Sync for VideoRenderer {}

#[allow(dead_code)]
fn _check(r: &VideoRenderer) -> Result<ID3D11DeviceChild> { r.vs.cast() }
