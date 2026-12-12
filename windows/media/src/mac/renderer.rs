//! Draws decoded NV12 frames with wgpu (Metal) inside the app's render pass: NV12 → RGB in a fragment shader
//! (BT.601/709/2020, limited or full range), a source rectangle in normalised frame coordinates (one lens, pan /
//! zoom) and a destination rectangle in pixels of the target. One draw of 4 vertices, no vertex buffer: the same
//! scheme as the Direct3D renderer.
//!
//! The decoded pictures live in Core Video buffers, not in wgpu: each on-screen view ([`VideoTarget`]) uploads the
//! newest picture's two planes into its own textures (once per new picture) and draws from them.

use crate::frame::{matrix, VideoFrame};
use crate::rect::Rect;

const WGSL: &str = r#"
struct C {
    dst: vec4<f32>,      // destination in NDC: x0, y0, x1, y1
    src: vec4<f32>,      // source in texture coordinates
    clamp_y: vec4<f32>,  // where luma may be sampled (inside the picture, half a texel in)
    clamp_c: vec4<f32>,  // the same for chroma
    m0: vec4<f32>,       // R = dot(m0, (Y, Cb, Cr, 1))
    m1: vec4<f32>,       // G
    m2: vec4<f32>,       // B
};
@group(0) @binding(0) var<uniform> c: C;
@group(0) @binding(1) var tex_y: texture_2d<f32>;
@group(0) @binding(2) var tex_c: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct VO { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex fn vs(@builtin(vertex_index) id: u32) -> VO {
    let t = vec2<f32>(f32(id & 1u), f32(id >> 1u));
    var o: VO;
    o.pos = vec4<f32>(mix(c.dst.x, c.dst.z, t.x), mix(c.dst.y, c.dst.w, t.y), 0.0, 1.0);
    o.uv = vec2<f32>(mix(c.src.x, c.src.z, t.x), mix(c.src.y, c.src.w, t.y));
    return o;
}

@fragment fn fs(i: VO) -> @location(0) vec4<f32> {
    let y = textureSample(tex_y, samp, clamp(i.uv, c.clamp_y.xy, c.clamp_y.zw)).r;
    let uv = textureSample(tex_c, samp, clamp(i.uv, c.clamp_c.xy, c.clamp_c.zw)).rg;
    let v = vec4<f32>(y, uv, 1.0);
    return vec4<f32>(saturate(dot(c.m0, v)), saturate(dot(c.m1, v)), saturate(dot(c.m2, v)), 1.0);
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

impl Constants {
    fn bytes(&self) -> &[u8] {
        // SAFETY: plain f32s, no padding.
        unsafe { std::slice::from_raw_parts(self as *const Constants as *const u8, std::mem::size_of::<Constants>()) }
    }
}

/// The pipeline and sampler. Make one for the app's device and target format.
pub struct VideoRenderer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl VideoRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> VideoRenderer {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("video"), source: wgpu::ShaderSource::Wgsl(WGSL.into()) });
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("video"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                tex(1),
                tex(2),
                wgpu::BindGroupLayoutEntry { binding: 3, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("video"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("video"),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("video"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        VideoRenderer { pipeline, layout, sampler }
    }
}

/// The GPU side of one video view: the newest picture's planes as textures, and one uniform buffer per draw.
#[derive(Default)]
pub struct VideoTarget {
    planes: Option<Planes>,
    /// The picture in the textures (its sequence number; 0: none).
    shown: u64,
    draws: usize,
}

struct Planes {
    size: (u32, u32),
    y: wgpu::Texture,
    uv: wgpu::Texture,
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
}

impl VideoTarget {
    pub fn new() -> VideoTarget { VideoTarget::default() }

    /// Before the render pass: upload `frame` if it's new, and set up `draws` (the part of the frame, and where it
    /// goes in pixels of a `target`-sized render target). No frame: nothing is drawn.
    pub fn prepare(&mut self, r: &VideoRenderer, device: &wgpu::Device, queue: &wgpu::Queue, frame: Option<&VideoFrame>, draws: &[(Rect, Rect)], target: [u32; 2]) {
        let Some(frame) = frame else {
            self.draws = 0;
            return;
        };
        let s = &frame.surface;
        let size = (s.tex_width.max(2), s.tex_height.max(2));
        if self.planes.as_ref().is_none_or(|p| p.size != size) {
            let mk = |w, h, format| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("video plane"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            };
            self.planes = Some(Planes {
                size,
                y: mk(size.0, size.1, wgpu::TextureFormat::R8Unorm),
                uv: mk(size.0.div_ceil(2), size.1.div_ceil(2), wgpu::TextureFormat::Rg8Unorm),
                slots: Vec::new(),
            });
            self.shown = 0;
        }
        let planes = self.planes.as_mut().unwrap();
        let id = s.seq;
        // (Marked shown only once its planes are in: a picture that couldn't be read is tried again next frame.)
        if id != self.shown
            && s.with_planes(|p| {
                let put = |tex: &wgpu::Texture, data: &[u8], stride: usize, w: u32, h: u32| {
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                        data,
                        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride as u32), rows_per_image: Some(h) },
                        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    );
                };
                let (w, h) = ((p.width as u32).min(size.0), (p.height as u32).min(size.1));
                put(&planes.y, p.y, p.y_stride, w, h);
                put(&planes.uv, p.uv, p.uv_stride, w.div_ceil(2), h.div_ceil(2));
            })
            .is_some()
        {
            self.shown = id;
        }
        while planes.slots.len() < draws.len() {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("video constants"),
                size: std::mem::size_of::<Constants>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let vy = planes.y.create_view(&Default::default());
            let vuv = planes.uv.create_view(&Default::default());
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("video"),
                layout: &r.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&vy) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&vuv) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&r.sampler) },
                ],
            });
            planes.slots.push((buf, bind));
        }
        let uv = frame.uv_rect;
        let (uw, uh) = (uv[2] - uv[0], uv[3] - uv[1]);
        let (hx, hy) = (0.5 / size.0 as f32, 0.5 / size.1 as f32);
        let (tw, th) = (target[0].max(1) as f32, target[1].max(1) as f32);
        for (i, (src, dst)) in draws.iter().enumerate() {
            let c = Constants {
                dst: [dst.x0 / tw * 2.0 - 1.0, 1.0 - dst.y0 / th * 2.0, dst.x1 / tw * 2.0 - 1.0, 1.0 - dst.y1 / th * 2.0],
                src: [uv[0] + src.x0 * uw, uv[1] + src.y0 * uh, uv[0] + src.x1 * uw, uv[1] + src.y1 * uh],
                clamp_y: [uv[0] + hx, uv[1] + hy, uv[2] - hx, uv[3] - hy],
                clamp_c: [uv[0] + 2.0 * hx, uv[1] + 2.0 * hy, uv[2] - 2.0 * hx, uv[3] - 2.0 * hy],
                m: matrix(frame.color),
            };
            queue.write_buffer(&planes.slots[i].0, 0, c.bytes());
        }
        self.draws = draws.len();
    }

    /// In the render pass (its scissor the clip): draw what [`prepare`] set up, over the whole `target`-sized
    /// viewport (the pass's own viewport may be cut down to the part on screen).
    ///
    /// [`prepare`]: VideoTarget::prepare
    pub fn paint(&self, r: &VideoRenderer, pass: &mut wgpu::RenderPass<'_>, target: [u32; 2]) {
        let Some(planes) = &self.planes else { return };
        if self.shown == 0 || self.draws == 0 {
            return;
        }
        pass.set_viewport(0.0, 0.0, target[0] as f32, target[1] as f32, 0.0, 1.0);
        pass.set_pipeline(&r.pipeline);
        for (_, bind) in planes.slots.iter().take(self.draws) {
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..4, 0..1);
        }
    }
}
