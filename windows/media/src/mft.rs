//! Media Foundation decoder MFTs (Microsoft's H.264 decoder, and an HEVC decoder MFT where one is installed),
//! hardware-accelerated through the shared device's IMFDXGIDeviceManager, in low-latency mode. Hardware output
//! is the MFT's own NV12 texture (array slice), drawn in place; software output is uploaded into a texture.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use eufy_core::api::VideoCodec;
use windows::core::{Interface, GUID};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};

use crate::decoder::{Backend, DecodeError};
use crate::frame::{ColorSpace, Matrix, ReadyProbe, Surface, VideoFrame};
use crate::gpu::Gpu;
use crate::util::{com_init, fail, mf_startup, now_ns, SendCom};

pub(crate) struct MftDecoder {
    gpu: Arc<Gpu>,
    mft: IMFTransform,
    name: &'static str,
    hardware: bool,
    // Output format.
    width: u32,
    height: u32,
    crop: [u32; 4],
    stride: u32,
    color: ColorSpace,
    color_signalled: bool,
    provides_samples: bool,
    out_size: u32,
    views: HashMap<(usize, u32), (ID3D11ShaderResourceView, ID3D11ShaderResourceView)>,
    uploads: Vec<Arc<Surface>>,
    copies: Vec<Arc<Surface>>,
    probe: Option<ReadyProbe>,
    started: Vec<(i64, i64)>,
}

unsafe impl Send for MftDecoder {}

fn subtype(codec: VideoCodec) -> GUID {
    match codec {
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::H265 => MFVideoFormat_HEVC,
    }
}

/// Synchronous decoder MFTs for `codec` that output NV12, best first (Microsoft's H.264 decoder first for H.264).
fn candidates(codec: VideoCodec) -> Vec<(IMFTransform, String)> {
    let mut out = Vec::new();
    if codec == VideoCodec::H264 {
        if let Ok(t) = unsafe { CoCreateInstance::<_, IMFTransform>(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) } {
            out.push((t, "Microsoft H264 Video Decoder MFT".to_string()));
            return out;
        }
    }
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(codec) };
    let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let mut acts: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut n = 0u32;
    let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER;
    if unsafe { MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, flags, Some(&input), Some(&output), &mut acts, &mut n) }.is_ok() && !acts.is_null() {
        let list = unsafe { std::slice::from_raw_parts_mut(acts, n as usize) };
        for a in list.iter_mut() {
            if let Some(act) = a.take() {
                let name = unsafe {
                    let mut p = windows::core::PWSTR::null();
                    let mut len = 0;
                    if act.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut len).is_ok() {
                        let s = p.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(p.0 as _));
                        s
                    } else {
                        String::from("decoder MFT")
                    }
                };
                if let Ok(t) = unsafe { act.ActivateObject::<IMFTransform>() } {
                    out.push((t, name));
                }
            }
        }
        unsafe { CoTaskMemFree(Some(acts as _)) };
    }
    out
}

impl MftDecoder {
    pub(crate) fn new(gpu: Arc<Gpu>, codec: VideoCodec, hardware: bool, width: u32, height: u32, measure: bool) -> windows::core::Result<Self> {
        com_init();
        mf_startup()?;
        let mut last = fail(format!("no {codec:?} decoder MFT installed"));
        for (mft, name) in candidates(codec) {
            match Self::setup(&gpu, mft, codec, hardware, width, height) {
                Ok((mft, provides, out_size)) => {
                    let probe = if measure && hardware { Some(ReadyProbe::new(gpu.device())?) } else { None };
                    let label: &'static str = Box::leak(format!("{name} ({})", if hardware { "hardware" } else { "software" }).into_boxed_str());
                    let mut d = MftDecoder {
                        gpu,
                        mft,
                        name: label,
                        hardware,
                        width: 0,
                        height: 0,
                        crop: [0; 4],
                        stride: 0,
                        color: ColorSpace::default(),
                        color_signalled: false,
                        provides_samples: provides,
                        out_size,
                        views: HashMap::new(),
                        uploads: Vec::new(),
                        copies: Vec::new(),
                        probe,
                        started: Vec::new(),
                    };
                    d.read_output_type()?;
                    return Ok(d);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn setup(gpu: &Gpu, mft: IMFTransform, codec: VideoCodec, hardware: bool, width: u32, height: u32) -> windows::core::Result<(IMFTransform, bool, u32)> {
        unsafe {
            let attrs = mft.GetAttributes()?;
            if hardware {
                if attrs.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                    return Err(fail("the MFT isn't D3D11-aware"));
                }
                let mgr = gpu.dxgi_manager()?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)?;
            }
            // Low latency: a picture out for every picture in (no reorder wait).
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            if let Ok(api) = mft.cast::<ICodecAPI>() {
                use windows::Win32::System::Variant::*;
                let mut v = VARIANT::default();
                (*v.Anonymous.Anonymous).vt = VT_BOOL;
                (*v.Anonymous.Anonymous).Anonymous.boolVal = windows::Win32::Foundation::VARIANT_TRUE;
                let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &v);
            }
            let it = MFCreateMediaType()?;
            it.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            it.SetGUID(&MF_MT_SUBTYPE, &subtype(codec))?;
            it.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            if width > 0 && height > 0 {
                it.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
            }
            mft.SetInputType(0, &it, 0)?;
            if hardware {
                if let Ok(oa) = mft.GetOutputStreamAttributes(0) {
                    // Shader-readable output surfaces (drawn in place), and a few spare ones for the frames on screen.
                    let _ = oa.SetUINT32(&MF_SA_D3D11_BINDFLAGS, (D3D11_BIND_DECODER.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32);
                    let _ = oa.SetUINT32(&MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT, 6);
                }
            }
            Self::choose_output(&mft)?;
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
            let info = mft.GetOutputStreamInfo(0)?;
            let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0;
            if hardware && !provides {
                return Err(fail("the MFT doesn't allocate its output samples"));
            }
            Ok((mft, provides, info.cbSize))
        }
    }

    fn choose_output(mft: &IMFTransform) -> windows::core::Result<()> {
        unsafe {
            for i in 0.. {
                let t = mft.GetOutputAvailableType(0, i)?;
                if t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    return mft.SetOutputType(0, &t, 0);
                }
            }
        }
        Err(fail("no NV12 output"))
    }

    fn read_output_type(&mut self) -> windows::core::Result<()> {
        unsafe {
            let t = self.mft.GetOutputCurrentType(0)?;
            let size = t.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            self.width = (size >> 32) as u32;
            self.height = size as u32;
            self.crop = [0, 0, self.width, self.height];
            let mut area = MFVideoArea::default();
            let buf = std::slice::from_raw_parts_mut(&mut area as *mut _ as *mut u8, std::mem::size_of::<MFVideoArea>());
            if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, buf, None).is_ok() && area.Area.cx > 0 && area.Area.cy > 0 {
                let x = area.OffsetX.value.max(0) as u32;
                let y = area.OffsetY.value.max(0) as u32;
                self.crop = [x, y, (x + area.Area.cx as u32).min(self.width), (y + area.Area.cy as u32).min(self.height)];
            }
            self.stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(self.width as i32).unsigned_abs();
            if self.stride == 0 { self.stride = self.width; }
            let dh = self.crop[3] - self.crop[1];
            let matrix = t.GetUINT32(&MF_MT_YUV_MATRIX).ok();
            let range = t.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).ok();
            self.color_signalled = matrix.is_some();
            self.color = ColorSpace {
                matrix: match matrix {
                    Some(1) => Matrix::Bt709,
                    Some(2) => Matrix::Bt601,
                    Some(4) | Some(5) => Matrix::Bt2020,
                    _ => if dh >= 720 { Matrix::Bt709 } else { Matrix::Bt601 },
                },
                full_range: range == Some(MFNominalRange_0_255.0 as u32),
            };
            let info = self.mft.GetOutputStreamInfo(0)?;
            self.out_size = info.cbSize;
        }
        self.views.clear();
        Ok(())
    }

    fn drain_output(&mut self, out: &mut Vec<VideoFrame>) -> Result<(), DecodeError> {
        loop {
            let sample = if self.provides_samples {
                None
            } else {
                unsafe {
                    let s = MFCreateSample().map_err(|e| DecodeError::Fatal(e.to_string()))?;
                    let b = MFCreateMemoryBuffer(self.out_size.max(self.width * self.height * 3 / 2)).map_err(|e| DecodeError::Fatal(e.to_string()))?;
                    s.AddBuffer(&b).map_err(|e| DecodeError::Fatal(e.to_string()))?;
                    Some(s)
                }
            };
            let mut odb = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(sample), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
            let mut status = 0u32;
            let r = unsafe { self.mft.ProcessOutput(0, &mut odb, &mut status) };
            let sample = unsafe { ManuallyDrop::take(&mut odb[0].pSample) };
            drop(unsafe { ManuallyDrop::take(&mut odb[0].pEvents) });
            match r {
                Ok(()) => {
                    if let Some(s) = sample {
                        if let Some(f) = self.frame(s)? {
                            out.push(f);
                        }
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // New size/format (a resolution change): renegotiate and carry on.
                    Self::choose_output(&self.mft).map_err(|e| DecodeError::Fatal(format!("output renegotiation: {e}")))?;
                    self.read_output_type().map_err(|e| DecodeError::Fatal(e.to_string()))?;
                    self.uploads.clear();
                    self.copies.clear();
                }
                Err(e) => return Err(DecodeError::Fatal(format!("ProcessOutput: {e}"))),
            }
        }
    }

    fn frame(&mut self, sample: IMFSample) -> Result<Option<VideoFrame>, DecodeError> {
        let err = |e: windows::core::Error| DecodeError::Fatal(e.to_string());
        let ts_ms = unsafe { sample.GetSampleTime() }.unwrap_or(0) / 10_000;
        let started = self.started.iter().position(|&(t, _)| t == ts_ms).map(|i| self.started.remove(i).1).unwrap_or(0);
        let device = self.gpu.device().clone();
        let surface = if self.hardware {
            let buf = unsafe { sample.GetBufferByIndex(0) }.map_err(err)?;
            let dxgi: IMFDXGIBuffer = buf.cast().map_err(err)?;
            let mut raw = std::ptr::null_mut();
            unsafe { dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw) }.map_err(err)?;
            let tex = unsafe { ID3D11Texture2D::from_raw(raw) };
            let slice = unsafe { dxgi.GetSubresourceIndex() }.map_err(err)?;
            let key = (tex.as_raw() as usize, slice);
            if !self.views.contains_key(&key) {
                if let Ok(v) = Surface::views(&device, &tex, slice) {
                    if self.views.len() > 64 { self.views.clear(); }
                    self.views.insert(key, v);
                }
            }
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { tex.GetDesc(&mut desc) };
            match self.views.get(&key) {
                Some((y, uv)) => Arc::new(Surface {
                    texture: tex,
                    slice,
                    srv_y: y.clone(),
                    srv_uv: uv.clone(),
                    tex_width: desc.Width,
                    tex_height: desc.Height,
                    _sample: Some(SendCom(sample)),
                }),
                None => {
                    // The MFT's surfaces can't be shader-read: copy out on the GPU.
                    let dst = Self::recycle(&mut self.copies, &device, self.width, self.height).map_err(err)?;
                    let bx = D3D11_BOX { left: 0, top: 0, front: 0, right: self.width & !1, bottom: self.height & !1, back: 1 };
                    unsafe { self.gpu.context().CopySubresourceRegion(&dst.texture, 0, 0, 0, 0, &tex, slice, Some(&bx)) };
                    dst
                }
            }
        } else {
            let buf = unsafe { sample.ConvertToContiguousBuffer() }.map_err(err)?;
            let dst = Self::recycle(&mut self.uploads, &device, self.width, self.height).map_err(err)?;
            unsafe {
                let mut p = std::ptr::null_mut();
                let mut len = 0u32;
                buf.Lock(&mut p, None, Some(&mut len)).map_err(err)?;
                let need = self.stride as usize * self.height as usize * 3 / 2;
                if len as usize >= need {
                    self.gpu.context().UpdateSubresource(&dst.texture, 0, None, p as *const _, self.stride, 0);
                }
                let _ = buf.Unlock();
            }
            dst
        };
        let done = self.probe.as_ref().map(|p| p.wait(&self.gpu, &surface.texture, surface.slice)).unwrap_or(0);
        let (tw, th) = (surface.tex_width as f32, surface.tex_height as f32);
        let c = self.crop;
        Ok(Some(VideoFrame {
            uv_rect: [c[0] as f32 / tw, c[1] as f32 / th, c[2] as f32 / tw, c[3] as f32 / th],
            surface,
            width: c[2] - c[0],
            height: c[3] - c[1],
            color: self.color,
            timestamp_ms: ts_ms,
            decode_start_ns: started,
            decode_done_ns: done,
            published_ns: 0,
            decoder: self.name,
        }))
    }

    fn recycle(pool: &mut Vec<Arc<Surface>>, device: &ID3D11Device, w: u32, h: u32) -> windows::core::Result<Arc<Surface>> {
        if let Some(s) = pool.iter().find(|s| Arc::strong_count(s) == 1) {
            return Ok(s.clone());
        }
        let s = Arc::new(Surface::standalone(device, w, h)?);
        if pool.len() < 8 {
            pool.push(s.clone());
        }
        Ok(s)
    }
}

impl Backend for MftDecoder {
    fn name(&self) -> &'static str { self.name }
    fn hardware(&self) -> bool { self.hardware }

    fn decode(&mut self, au: &[u8], keyframe: bool, ts_ms: i64, out: &mut Vec<VideoFrame>) -> Result<(), DecodeError> {
        let err = |e: windows::core::Error| DecodeError::Fatal(e.to_string());
        let sample = unsafe {
            let s = MFCreateSample().map_err(err)?;
            let b = MFCreateMemoryBuffer(au.len() as u32).map_err(err)?;
            let mut p = std::ptr::null_mut();
            b.Lock(&mut p, None, None).map_err(err)?;
            std::ptr::copy_nonoverlapping(au.as_ptr(), p, au.len());
            let _ = b.Unlock();
            b.SetCurrentLength(au.len() as u32).map_err(err)?;
            s.AddBuffer(&b).map_err(err)?;
            s.SetSampleTime(ts_ms * 10_000).map_err(err)?;
            if keyframe {
                let _ = s.SetUINT32(&MFSampleExtension_CleanPoint, 1);
            }
            s
        };
        if self.started.len() > 32 { self.started.remove(0); }
        self.started.push((ts_ms, now_ns()));
        for attempt in 0..2 {
            match unsafe { self.mft.ProcessInput(0, &sample, 0) } {
                Ok(()) => break,
                Err(e) if e.code() == MF_E_NOTACCEPTING && attempt == 0 => self.drain_output(out)?,
                Err(e) => return Err(DecodeError::Fatal(format!("ProcessInput: {e}"))),
            }
        }
        self.drain_output(out)
    }

    fn flush(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
        self.started.clear();
    }

    fn drain(&mut self, _out: &mut Vec<VideoFrame>) {}
}

impl Drop for MftDecoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if self.hardware {
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            }
        }
    }
}
