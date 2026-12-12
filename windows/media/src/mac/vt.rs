//! The macOS video decoder backend: a VideoToolbox decompression session (hardware, or Apple's software decoder),
//! fed length-prefixed NAL units with the stream's parameter sets in its format description, giving NV12 Core
//! Video pixel buffers.
//!
//! Decodes are synchronous (the picture is out when the call returns) and come out in decode order: the cameras
//! send no B-frames, and the decoder thread orders pictures by their due time anyway. A keyframe with other
//! parameter sets (the S4's day / night sizes) makes a new session unless the old one accepts them.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::base::{kCFAllocatorDefault, CFEqual, CFRelease, OSStatus};
use eufy_core::api::VideoCodec;

use super::ffi::*;
use crate::decoder::{Backend, DecodeError};
use crate::frame::{ColorSpace, Matrix, VideoFrame};
use crate::util::now_ns;

/// A decoded picture: a retained NV12 Core Video pixel buffer (video range: the session converts to it).
pub(crate) struct Surface {
    buf: CVPixelBufferRef,
    /// Which picture this is (counts up): how a view knows it has a new one to upload.
    pub(crate) seq: u64,
    pub(crate) tex_width: u32,
    pub(crate) tex_height: u32,
}

// Core Video buffers are reference counted and may be read from any thread (each read locks its base address).
unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}

impl Drop for Surface {
    fn drop(&mut self) { unsafe { CVPixelBufferRelease(self.buf) } }
}

/// The two planes of a locked picture.
pub(crate) struct Planes<'a> {
    pub y: &'a [u8],
    pub y_stride: usize,
    pub uv: &'a [u8],
    pub uv_stride: usize,
    /// The luma plane's size (the chroma plane is half of it each way).
    pub width: usize,
    pub height: usize,
}

impl Surface {
    /// Read the picture's planes (locked read-only meanwhile). None if it can't be locked.
    pub(crate) fn with_planes<R>(&self, f: impl FnOnce(&Planes) -> R) -> Option<R> {
        unsafe {
            if CVPixelBufferGetPlaneCount(self.buf) < 2 || CVPixelBufferLockBaseAddress(self.buf, kCVPixelBufferLock_ReadOnly) != 0 {
                return None;
            }
            let y = CVPixelBufferGetBaseAddressOfPlane(self.buf, 0);
            let uv = CVPixelBufferGetBaseAddressOfPlane(self.buf, 1);
            let r = (!y.is_null() && !uv.is_null()).then(|| {
                let y_stride = CVPixelBufferGetBytesPerRowOfPlane(self.buf, 0);
                let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(self.buf, 1);
                let (w, h) = (CVPixelBufferGetWidthOfPlane(self.buf, 0), CVPixelBufferGetHeightOfPlane(self.buf, 0));
                let uv_h = CVPixelBufferGetHeightOfPlane(self.buf, 1);
                f(&Planes {
                    y: std::slice::from_raw_parts(y, y_stride * h),
                    y_stride,
                    uv: std::slice::from_raw_parts(uv, uv_stride * uv_h),
                    uv_stride,
                    width: w,
                    height: h,
                })
            });
            CVPixelBufferUnlockBaseAddress(self.buf, kCVPixelBufferLock_ReadOnly);
            r
        }
    }
}

impl VideoFrame {
    pub fn uv_rect(&self) -> [f32; 4] { self.uv_rect }

    /// Copy the picture out as tightly packed NV12 (width x height, then the interleaved chroma). For snapshots.
    pub fn read_nv12(&self, _gpu: &crate::Gpu) -> Result<Vec<u8>, String> {
        let s = &self.surface;
        let x0 = ((self.uv_rect[0] * s.tex_width as f32).round() as usize) & !1;
        let y0 = ((self.uv_rect[1] * s.tex_height as f32).round() as usize) & !1;
        let (w, h) = (self.width as usize & !1, self.height as usize & !1);
        s.with_planes(|p| {
            let mut out = vec![0u8; w * h * 3 / 2];
            for y in 0..h.min(p.height - y0) {
                let src = &p.y[(y0 + y) * p.y_stride + x0..];
                out[y * w..y * w + w].copy_from_slice(&src[..w]);
            }
            for y in 0..(h / 2).min(p.height / 2 - y0 / 2) {
                let src = &p.uv[(y0 / 2 + y) * p.uv_stride + x0..];
                out[w * h + y * w..w * h + y * w + w].copy_from_slice(&src[..w]);
            }
            out
        })
        .ok_or_else(|| "the picture can't be read".to_string())
    }
}

/// What the session's callback hands back: (picture, timestamp ms), or the status of a failed decode.
type Outs = Mutex<Vec<Result<(CVPixelBufferRef, i64), OSStatus>>>;

extern "C" fn on_output(refcon: *mut c_void, _frame: *mut c_void, status: OSStatus, _info: u32, image: CVPixelBufferRef, pts: CMTime, _dur: CMTime) {
    // SAFETY: the refcon is the decoder's `Outs`, which outlives its session.
    let outs = unsafe { &*(refcon as *const Outs) };
    let r = if status == 0 && !image.is_null() { Ok((unsafe { CVPixelBufferRetain(image) }, pts.as_ms().unwrap_or(0))) } else { Err(status) };
    outs.lock().unwrap().push(r);
}

pub(crate) struct VtDecoder {
    codec: VideoCodec,
    hardware: bool,
    session: VTDecompressionSessionRef,
    format: CMFormatDescriptionRef,
    /// The parameter sets the format was made from (VPS, SPS, PPS).
    params: Vec<Vec<u8>>,
    outs: Arc<Outs>,
    /// Length-prefixed copy of the access unit being decoded (reused).
    sample: Vec<u8>,
}

// The session is used from the decoder thread only; its callback touches only `outs`.
unsafe impl Send for VtDecoder {}

impl VtDecoder {
    /// A decoder for `codec`; its session is made at the first keyframe (it needs the parameter sets).
    pub(crate) fn new(codec: VideoCodec, hardware: bool) -> VtDecoder {
        VtDecoder { codec, hardware, session: ptr::null(), format: ptr::null(), params: Vec::new(), outs: Arc::new(Mutex::new(Vec::new())), sample: Vec::new() }
    }

    /// The access unit's parameter sets in the order the format wants them (VPS, SPS, PPS), if it has them all.
    fn params_of(&self, nals: &[&[u8]]) -> Option<Vec<Vec<u8>>> {
        let types: &[u8] = match self.codec { VideoCodec::H264 => &[7, 8], VideoCodec::H265 => &[32, 33, 34] };
        let kind = |n: &[u8]| match self.codec { VideoCodec::H264 => n[0] & 0x1f, VideoCodec::H265 => (n[0] >> 1) & 0x3f };
        let mut out = Vec::new();
        for t in types {
            let mut found = false;
            for n in nals.iter().filter(|n| !n.is_empty() && kind(n) == *t) {
                out.push(n.to_vec());
                found = true;
            }
            if !found {
                return None;
            }
        }
        Some(out)
    }

    fn make_format(&self, params: &[Vec<u8>]) -> Result<CMFormatDescriptionRef, String> {
        let ptrs: Vec<*const u8> = params.iter().map(|p| p.as_ptr()).collect();
        let sizes: Vec<usize> = params.iter().map(|p| p.len()).collect();
        let mut fmt: CMFormatDescriptionRef = ptr::null();
        let st = unsafe {
            match self.codec {
                VideoCodec::H264 => CMVideoFormatDescriptionCreateFromH264ParameterSets(kCFAllocatorDefault, ptrs.len(), ptrs.as_ptr(), sizes.as_ptr(), 4, &mut fmt),
                VideoCodec::H265 => {
                    CMVideoFormatDescriptionCreateFromHEVCParameterSets(kCFAllocatorDefault, ptrs.len(), ptrs.as_ptr(), sizes.as_ptr(), 4, ptr::null(), &mut fmt)
                }
            }
        };
        if st != 0 || fmt.is_null() {
            return Err(format!("parameter sets refused ({st})"));
        }
        Ok(fmt)
    }

    fn make_session(&mut self, fmt: CMFormatDescriptionRef) -> Result<(), String> {
        let hw = CFBoolean::from(self.hardware);
        let spec: CFDictionary<CFString, CFBoolean> = unsafe {
            let mut pairs = vec![(CFString::wrap_under_get_rule(kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder), hw.clone())];
            if self.hardware {
                pairs.push((CFString::wrap_under_get_rule(kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder), hw));
            }
            CFDictionary::from_CFType_pairs(&pairs)
        };
        let attrs: CFDictionary<CFString, CFType> = unsafe {
            let empty: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[]);
            CFDictionary::from_CFType_pairs(&[
                (CFString::wrap_under_get_rule(kCVPixelBufferPixelFormatTypeKey), CFNumber::from(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32).as_CFType()),
                (CFString::wrap_under_get_rule(kCVPixelBufferIOSurfacePropertiesKey), empty.as_CFType()),
            ])
        };
        let record = VTDecompressionOutputCallbackRecord { callback: on_output, refcon: Arc::as_ptr(&self.outs) as *mut c_void };
        let mut session: VTDecompressionSessionRef = ptr::null();
        let st = unsafe { VTDecompressionSessionCreate(kCFAllocatorDefault, fmt, spec.as_concrete_TypeRef(), attrs.as_concrete_TypeRef(), &record, &mut session) };
        if st != 0 || session.is_null() {
            return Err(format!("no {} decoder ({st})", if self.hardware { "hardware" } else { "software" }));
        }
        self.close_session();
        self.session = session;
        Ok(())
    }

    fn close_session(&mut self) {
        unsafe {
            if !self.session.is_null() {
                VTDecompressionSessionWaitForAsynchronousFrames(self.session);
                VTDecompressionSessionInvalidate(self.session);
                CFRelease(self.session);
                self.session = ptr::null();
            }
        }
        self.take_outs(&mut Vec::new());
    }

    /// A keyframe: make sure the session decodes its parameter sets.
    fn on_key(&mut self, nals: &[&[u8]]) -> Result<(), DecodeError> {
        let Some(params) = self.params_of(nals) else {
            return if self.session.is_null() { Err(DecodeError::NeedKey("keyframe without parameter sets".into())) } else { Ok(()) };
        };
        if params == self.params && !self.session.is_null() {
            return Ok(());
        }
        let fmt = self.make_format(&params).map_err(DecodeError::NeedKey)?;
        let same = !self.format.is_null() && unsafe { CFEqual(fmt, self.format) } != 0;
        if self.session.is_null() || !(same || unsafe { VTDecompressionSessionCanAcceptFormatDescription(self.session, fmt) } != 0) {
            if let Err(e) = self.make_session(fmt) {
                unsafe { CFRelease(fmt) };
                return Err(DecodeError::Fatal(e));
            }
        }
        if !self.format.is_null() {
            unsafe { CFRelease(self.format) };
        }
        self.format = fmt;
        self.params = params;
        Ok(())
    }

    /// Pictures the session has given back, as frames (failed decodes are dropped).
    fn take_outs(&mut self, out: &mut Vec<VideoFrame>) -> Option<OSStatus> {
        let mut failed = None;
        for r in std::mem::take(&mut *self.outs.lock().unwrap()) {
            match r {
                Ok((buf, ts)) => out.push(frame_of(buf, ts, if self.hardware { "VideoToolbox" } else { "VideoToolbox (software)" })),
                Err(st) => failed = Some(st),
            }
        }
        failed
    }
}

impl Drop for VtDecoder {
    fn drop(&mut self) {
        self.close_session();
        if !self.format.is_null() {
            unsafe { CFRelease(self.format) };
        }
    }
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// A parameter set (they go in the format description, not in the samples).
fn is_param(codec: VideoCodec, nal: &[u8]) -> bool {
    match codec {
        VideoCodec::H264 => matches!(nal[0] & 0x1f, 7 | 8),
        VideoCodec::H265 => matches!((nal[0] >> 1) & 0x3f, 32..=34),
    }
}

/// A decoded buffer (retained) as a frame: its picture area (clean aperture) and colours.
fn frame_of(buf: CVPixelBufferRef, ts: i64, decoder: &'static str) -> VideoFrame {
    let (tw, th) = unsafe { (CVPixelBufferGetWidth(buf) as u32, CVPixelBufferGetHeight(buf) as u32) };
    let clean = unsafe { CVImageBufferGetCleanRect(buf) };
    let (x, y) = (clean.x.max(0.0) as u32, clean.y.max(0.0) as u32);
    let (w, h) = if clean.w >= 1.0 && clean.h >= 1.0 { ((clean.w as u32).min(tw - x.min(tw)), (clean.h as u32).min(th - y.min(th))) } else { (tw, th) };
    let matrix = unsafe {
        let m = CVBufferGetAttachment(buf, kCVImageBufferYCbCrMatrixKey, ptr::null_mut());
        let is = |k| !m.is_null() && CFEqual(m, k as *const c_void) != 0;
        if is(kCVImageBufferYCbCrMatrix_ITU_R_709_2) {
            Matrix::Bt709
        } else if is(kCVImageBufferYCbCrMatrix_ITU_R_601_4) || is(kCVImageBufferYCbCrMatrix_SMPTE_240M_1995) {
            Matrix::Bt601
        } else if is(kCVImageBufferYCbCrMatrix_ITU_R_2020) {
            Matrix::Bt2020
        } else {
            ColorSpace::from_vui(None, false, h).matrix
        }
    };
    let full_range = unsafe { CVPixelBufferGetPixelFormatType(buf) } == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange;
    let (ftw, fth) = (tw.max(1) as f32, th.max(1) as f32);
    VideoFrame {
        surface: Arc::new(Surface { buf, seq: SEQ.fetch_add(1, Ordering::Relaxed) + 1, tex_width: tw, tex_height: th }),
        width: w,
        height: h,
        uv_rect: [x as f32 / ftw, y as f32 / fth, (x + w) as f32 / ftw, (y + h) as f32 / fth],
        color: ColorSpace { matrix, full_range },
        timestamp_ms: ts,
        decode_start_ns: 0,
        decode_done_ns: 0,
        published_ns: 0,
        decoder,
    }
}

impl Backend for VtDecoder {
    fn name(&self) -> &'static str { if self.hardware { "VideoToolbox" } else { "VideoToolbox (software)" } }
    fn hardware(&self) -> bool { self.hardware }

    fn decode(&mut self, au: &[u8], keyframe: bool, ts_ms: i64, out: &mut Vec<VideoFrame>) -> Result<(), DecodeError> {
        let nals = crate::bits::nals(au);
        if keyframe {
            self.on_key(&nals)?;
        }
        if self.session.is_null() {
            return Err(DecodeError::NeedKey("no session yet".into()));
        }
        // Annex B → 4-byte lengths, without the parameter sets (they're in the format).
        self.sample.clear();
        for n in nals.iter().filter(|n| !n.is_empty() && !is_param(self.codec, n)) {
            self.sample.extend_from_slice(&(n.len() as u32).to_be_bytes());
            self.sample.extend_from_slice(n);
        }
        if self.sample.is_empty() {
            return Ok(());
        }
        let started = now_ns();
        let st = unsafe {
            let mut block: CMBlockBufferRef = ptr::null();
            let len = self.sample.len();
            let st = CMBlockBufferCreateWithMemoryBlock(kCFAllocatorDefault, ptr::null_mut(), len, kCFAllocatorDefault, ptr::null(), 0, len, kCMBlockBufferAssureMemoryNowFlag, &mut block);
            if st != 0 || block.is_null() {
                return Err(DecodeError::Fatal(format!("no block buffer ({st})")));
            }
            CMBlockBufferReplaceDataBytes(self.sample.as_ptr() as *const c_void, block, 0, len);
            let timing = CMSampleTimingInfo { duration: CMTime::invalid(), presentationTimeStamp: CMTime::ms(ts_ms), decodeTimeStamp: CMTime::invalid() };
            let mut sample: CMSampleBufferRef = ptr::null();
            let st = CMSampleBufferCreateReady(kCFAllocatorDefault, block, self.format, 1, 1, &timing, 1, &len, &mut sample);
            CFRelease(block);
            if st != 0 || sample.is_null() {
                return Err(DecodeError::Fatal(format!("no sample buffer ({st})")));
            }
            let mut info = 0u32;
            let st = VTDecompressionSessionDecodeFrame(self.session, sample, 0, ptr::null_mut(), &mut info);
            CFRelease(sample);
            st
        };
        let before = out.len();
        let failed = self.take_outs(out);
        for f in &mut out[before..] {
            f.decode_start_ns = started;
        }
        match st {
            0 => match failed {
                // Damaged data waits for the next keyframe; anything else is the decoder failing (counted toward
                // giving up on the hardware one).
                Some(e) if out.len() == before && e == kVTVideoDecoderBadDataErr => Err(DecodeError::NeedKey(format!("picture not decoded ({e})"))),
                Some(e) if out.len() == before => Err(DecodeError::Fatal(format!("picture not decoded ({e})"))),
                _ => Ok(()),
            },
            st if st == kVTVideoDecoderBadDataErr => Err(DecodeError::NeedKey(format!("bad data ({st})"))),
            _ => Err(DecodeError::Fatal(format!("decode failed ({st})"))),
        }
    }

    fn flush(&mut self) {
        if !self.session.is_null() {
            unsafe { VTDecompressionSessionWaitForAsynchronousFrames(self.session) };
        }
        self.take_outs(&mut Vec::new());
    }

    fn drain(&mut self, out: &mut Vec<VideoFrame>) {
        if !self.session.is_null() {
            unsafe { VTDecompressionSessionWaitForAsynchronousFrames(self.session) };
        }
        self.take_outs(out);
    }
}
