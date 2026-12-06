//! egui on Direct3D 11: the app's whole UI is drawn by this painter on the same device the video decoder uses, so
//! a video frame is drawn in place (an egui paint callback, see [`VideoCallback`]) between UI layers with no copies.
//!
//! egui hands over premultiplied, gamma-space colours: they're drawn into a UNORM target with premultiplied blending,
//! which is what egui expects.

use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::{ImageDelta, Primitive};
use egui::{ClippedPrimitive, ImageData, TextureId, TexturesDelta};
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SHADER: &str = r#"
cbuffer C : register(b0) { float2 screen; float2 pad; };
struct VI { float2 pos : POSITION; float2 uv : TEXCOORD; float4 col : COLOR; };
struct VO { float4 pos : SV_POSITION; float2 uv : TEXCOORD; float4 col : COLOR; };
VO vs(VI i) {
    VO o;
    o.pos = float4(i.pos.x / screen.x * 2.0 - 1.0, 1.0 - i.pos.y / screen.y * 2.0, 0.0, 1.0);
    o.uv = i.uv; o.col = i.col;
    return o;
}
Texture2D t0 : register(t0);
SamplerState s0 : register(s0);
float4 ps(VO i) : SV_TARGET { return i.col * t0.Sample(s0, i.uv); }
"#;

/// Something the app draws itself inside the UI (the video): called with the device context, the callback's
/// rectangle and clip rectangle in pixels, and the target size in pixels. The painter's state is restored after.
pub trait CustomPaint: Send + Sync {
    fn paint(&self, ctx: &ID3D11DeviceContext, rect_px: [f32; 4], clip_px: [f32; 4], target_px: [f32; 2]);
}

/// The egui paint callback payload for [`CustomPaint`]: `egui::PaintCallback { rect, callback: Arc::new(VideoCallback(..)) }`.
pub struct VideoCallback(pub Arc<dyn CustomPaint>);

struct Tex {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    size: [usize; 2],
}

pub struct Painter {
    device: ID3D11Device,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    cbuf: ID3D11Buffer,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    sampler_linear: ID3D11SamplerState,
    sampler_nearest: ID3D11SamplerState,
    vbuf: Option<(ID3D11Buffer, usize)>,
    ibuf: Option<(ID3D11Buffer, usize)>,
    textures: HashMap<TextureId, (Tex, bool /* nearest */)>,
}

fn compile(src: &str, entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    unsafe {
        let mut code = None;
        let mut errors = None;
        let r = D3DCompile(src.as_ptr() as _, src.len(), None, None, None, entry, target, 0, 0, &mut code, Some(&mut errors));
        if let Err(e) = r {
            if let Some(err) = errors {
                let msg = std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize());
                eprintln!("shader: {}", String::from_utf8_lossy(msg));
            }
            return Err(e);
        }
        Ok(code.unwrap())
    }
}

fn blob(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
    col: [u8; 4],
}

impl Painter {
    pub fn new(device: &ID3D11Device) -> windows::core::Result<Self> {
        unsafe {
            let vsb = compile(SHADER, s!("vs"), s!("vs_5_0"))?;
            let psb = compile(SHADER, s!("ps"), s!("ps_5_0"))?;
            let mut vs = None;
            device.CreateVertexShader(blob(&vsb), None, Some(&mut vs))?;
            let mut ps = None;
            device.CreatePixelShader(blob(&psb), None, Some(&mut ps))?;
            let elems = [
                D3D11_INPUT_ELEMENT_DESC { SemanticName: s!("POSITION"), SemanticIndex: 0, Format: DXGI_FORMAT_R32G32_FLOAT, InputSlot: 0, AlignedByteOffset: 0, InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA, InstanceDataStepRate: 0 },
                D3D11_INPUT_ELEMENT_DESC { SemanticName: s!("TEXCOORD"), SemanticIndex: 0, Format: DXGI_FORMAT_R32G32_FLOAT, InputSlot: 0, AlignedByteOffset: 8, InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA, InstanceDataStepRate: 0 },
                D3D11_INPUT_ELEMENT_DESC { SemanticName: s!("COLOR"), SemanticIndex: 0, Format: DXGI_FORMAT_R8G8B8A8_UNORM, InputSlot: 0, AlignedByteOffset: 16, InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA, InstanceDataStepRate: 0 },
            ];
            let mut layout = None;
            device.CreateInputLayout(&elems, blob(&vsb), Some(&mut layout))?;
            let mut cbuf = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC { ByteWidth: 16, Usage: D3D11_USAGE_DYNAMIC, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32, ..Default::default() },
                None,
                Some(&mut cbuf),
            )?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_INV_DEST_ALPHA,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&bd, Some(&mut blend))?;
            let mut raster = None;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ScissorEnable: true.into(), DepthClipEnable: false.into(), ..Default::default() },
                Some(&mut raster),
            )?;
            let sampler = |filter| -> windows::core::Result<ID3D11SamplerState> {
                let mut s = None;
                device.CreateSamplerState(
                    &D3D11_SAMPLER_DESC {
                        Filter: filter,
                        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                        MaxLOD: f32::MAX,
                        ..Default::default()
                    },
                    Some(&mut s),
                )?;
                Ok(s.unwrap())
            };
            Ok(Self {
                device: device.clone(),
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                layout: layout.unwrap(),
                cbuf: cbuf.unwrap(),
                blend: blend.unwrap(),
                raster: raster.unwrap(),
                sampler_linear: sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR)?,
                sampler_nearest: sampler(D3D11_FILTER_MIN_MAG_MIP_POINT)?,
                vbuf: None,
                ibuf: None,
                textures: HashMap::new(),
            })
        }
    }

    /// Apply egui's texture changes (before [`Painter::paint`]).
    pub fn update_textures(&mut self, ctx: &ID3D11DeviceContext, delta: &TexturesDelta) {
        for (id, ds) in &delta.set {
            for d in ds {
                if let Err(e) = self.set_texture(ctx, *id, d) {
                    eprintln!("texture {id:?}: {e}");
                }
            }
        }
    }

    pub fn free_textures(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    fn set_texture(&mut self, ctx: &ID3D11DeviceContext, id: TextureId, d: &ImageDelta) -> windows::core::Result<()> {
        let (size, pixels): ([usize; 2], Vec<u8>) = match &d.image {
            ImageData::Color(img) => (img.resolution(), img.pixels().iter().flat_map(|c| c.to_array()).collect()),
        };
        let nearest = d.options.magnification == egui::TextureFilter::Nearest;
        unsafe {
            if let (Some(pos), Some((tex, _))) = (d.pos, self.textures.get(&id)) {
                let b = D3D11_BOX { left: pos[0] as u32, top: pos[1] as u32, front: 0, right: (pos[0] + size[0]) as u32, bottom: (pos[1] + size[1]) as u32, back: 1 };
                ctx.UpdateSubresource(&tex.tex, 0, Some(&b), pixels.as_ptr() as _, (size[0] * 4) as u32, 0);
                return Ok(());
            }
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size[0] as u32,
                Height: size[1] as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let init = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr() as _, SysMemPitch: (size[0] * 4) as u32, SysMemSlicePitch: 0 };
            let mut tex = None;
            self.device.CreateTexture2D(&desc, Some(&init), Some(&mut tex))?;
            let tex = tex.unwrap();
            let mut srv = None;
            self.device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
            self.textures.insert(id, (Tex { tex, srv: srv.unwrap(), size }, nearest));
        }
        Ok(())
    }

    fn ensure_buffer(&self, slot: &mut Option<(ID3D11Buffer, usize)>, bytes: usize, bind: D3D11_BIND_FLAG) -> windows::core::Result<ID3D11Buffer> {
        if let Some((b, cap)) = slot {
            if *cap >= bytes {
                return Ok(b.clone());
            }
        }
        let cap = bytes.next_power_of_two().max(64 * 1024);
        let mut b = None;
        unsafe {
            self.device.CreateBuffer(
                &D3D11_BUFFER_DESC { ByteWidth: cap as u32, Usage: D3D11_USAGE_DYNAMIC, BindFlags: bind.0 as u32, CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32, ..Default::default() },
                None,
                Some(&mut b),
            )?;
        }
        let b = b.unwrap();
        *slot = Some((b.clone(), cap));
        Ok(b)
    }

    /// Draw egui's output into the bound render target (`size_px`: its size; `ppp`: pixels per point).
    pub fn paint(&mut self, ctx: &ID3D11DeviceContext, size_px: [u32; 2], ppp: f32, prims: &[ClippedPrimitive]) -> windows::core::Result<()> {
        // All meshes into one vertex/index buffer pair, drawn in order (callbacks in between).
        let (mut nv, mut ni) = (0usize, 0usize);
        for p in prims {
            if let Primitive::Mesh(m) = &p.primitive {
                nv += m.vertices.len();
                ni += m.indices.len();
            }
        }
        let mut vslot = self.vbuf.take();
        let mut islot = self.ibuf.take();
        let vb = self.ensure_buffer(&mut vslot, nv.max(1) * std::mem::size_of::<Vertex>(), D3D11_BIND_VERTEX_BUFFER)?;
        let ib = self.ensure_buffer(&mut islot, ni.max(1) * 4, D3D11_BIND_INDEX_BUFFER)?;
        self.vbuf = vslot;
        self.ibuf = islot;
        unsafe {
            let mut mv = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&vb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mv))?;
            let mut mi = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&ib, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mi))?;
            let vdst = std::slice::from_raw_parts_mut(mv.pData as *mut Vertex, nv);
            let idst = std::slice::from_raw_parts_mut(mi.pData as *mut u32, ni);
            let (mut vo, mut io) = (0usize, 0usize);
            for p in prims {
                if let Primitive::Mesh(m) = &p.primitive {
                    for (k, v) in m.vertices.iter().enumerate() {
                        vdst[vo + k] = Vertex { pos: [v.pos.x * ppp, v.pos.y * ppp], uv: [v.uv.x, v.uv.y], col: v.color.to_array() };
                    }
                    for (k, i) in m.indices.iter().enumerate() {
                        idst[io + k] = *i;
                    }
                    vo += m.vertices.len();
                    io += m.indices.len();
                }
            }
            ctx.Unmap(&vb, 0);
            ctx.Unmap(&ib, 0);

            let (w, h) = (size_px[0] as f32, size_px[1] as f32);
            let mut mc = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&self.cbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mc))?;
            *(mc.pData as *mut [f32; 4]) = [w, h, 0.0, 0.0];
            ctx.Unmap(&self.cbuf, 0);

            let set_state = |ctx: &ID3D11DeviceContext| {
                ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: w, Height: h, MinDepth: 0.0, MaxDepth: 1.0 }]));
                ctx.IASetInputLayout(&self.layout);
                ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                let stride = std::mem::size_of::<Vertex>() as u32;
                let offset = 0u32;
                ctx.IASetVertexBuffers(0, 1, Some(&Some(vb.clone())), Some(&stride), Some(&offset));
                ctx.IASetIndexBuffer(&ib, DXGI_FORMAT_R32_UINT, 0);
                ctx.VSSetShader(&self.vs, None);
                ctx.VSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
                ctx.PSSetShader(&self.ps, None);
                ctx.OMSetBlendState(&self.blend, Some(&[0.0; 4]), 0xffff_ffff);
                ctx.RSSetState(&self.raster);
            };
            set_state(ctx);

            let (mut vo, mut io) = (0i32, 0u32);
            for p in prims {
                let c = p.clip_rect;
                let clip = [
                    (c.min.x * ppp).round().clamp(0.0, w),
                    (c.min.y * ppp).round().clamp(0.0, h),
                    (c.max.x * ppp).round().clamp(0.0, w),
                    (c.max.y * ppp).round().clamp(0.0, h),
                ];
                if clip[2] <= clip[0] || clip[3] <= clip[1] {
                    if let Primitive::Mesh(m) = &p.primitive {
                        vo += m.vertices.len() as i32;
                        io += m.indices.len() as u32;
                    }
                    continue;
                }
                match &p.primitive {
                    Primitive::Mesh(m) => {
                        if let Some((t, nearest)) = self.textures.get(&m.texture_id) {
                            ctx.RSSetScissorRects(Some(&[RECT { left: clip[0] as i32, top: clip[1] as i32, right: clip[2] as i32, bottom: clip[3] as i32 }]));
                            ctx.PSSetShaderResources(0, Some(&[Some(t.srv.clone())]));
                            ctx.PSSetSamplers(0, Some(&[Some(if *nearest { self.sampler_nearest.clone() } else { self.sampler_linear.clone() })]));
                            ctx.DrawIndexed(m.indices.len() as u32, io, vo);
                        }
                        vo += m.vertices.len() as i32;
                        io += m.indices.len() as u32;
                    }
                    // (A see-through hole in the UI: nothing is drawn under it in this app.)
                    Primitive::Clear(_) => {}
                    Primitive::Callback(cb) => {
                        if let Some(v) = cb.callback.downcast_ref::<VideoCallback>() {
                            let r = cb.rect;
                            v.0.paint(ctx, [r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp], clip, [w, h]);
                            set_state(ctx);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Register an image the app made (camera pictures): RGBA, premultiplied (opaque pictures are as they are).
    #[allow(dead_code)]
    pub fn texture_size(&self, id: TextureId) -> Option<[usize; 2]> {
        self.textures.get(&id).map(|(t, _)| t.size)
    }
}

#[allow(dead_code)]
fn _iface_check(d: &ID3D11Device) -> windows::core::Result<ID3D11Device1> {
    d.cast()
}
