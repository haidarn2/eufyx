//! H.265 decoding straight on the GPU's video decoder (D3D11 video / DXVA, HEVC_VLD_MAIN), no Media Foundation.
//!
//! Windows only ships an HEVC decoder MFT with the (Store) HEVC Video Extensions, which this PC doesn't have,
//! while the GPU decodes HEVC Main in hardware. So this drives the hardware directly, as players like mpv/ffmpeg
//! (d3d11va) do: the host parses parameter sets and slice headers ([`crate::hevc`]), keeps the DPB, derives
//! POC and reference picture sets, and hands the decoder picture parameters, the slices and their offsets.
//! The decoder writes into slices of one NV12 texture array that are also shader-readable, so a decoded picture
//! is drawn from where it was decoded.

use std::collections::VecDeque;
use std::sync::Arc;

use windows::core::GUID;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::decoder::{Backend, DecodeError};
use crate::frame::{ColorSpace, ReadyProbe, Surface, VideoFrame};
use crate::gpu::Gpu;
use crate::hevc::*;
use crate::util::{fail, now_ns};

const E_PENDING: windows::core::HRESULT = windows::core::HRESULT(0x8000000Au32 as i32);
const DXVA_NO_ENCRYPT: GUID = GUID::from_u128(0x1b81bed0_a0c7_11d3_b984_00c04f2e73c5);

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct PicParamsHevc {
    pic_width_in_min_cbs_y: u16,
    pic_height_in_min_cbs_y: u16,
    format_and_sequence_info_flags: u16,
    curr_pic: u8,
    sps_max_dec_pic_buffering_minus1: u8,
    log2_min_luma_coding_block_size_minus3: u8,
    log2_diff_max_min_luma_coding_block_size: u8,
    log2_min_transform_block_size_minus2: u8,
    log2_diff_max_min_transform_block_size: u8,
    max_transform_hierarchy_depth_inter: u8,
    max_transform_hierarchy_depth_intra: u8,
    num_short_term_ref_pic_sets: u8,
    num_long_term_ref_pics_sps: u8,
    num_ref_idx_l0_default_active_minus1: u8,
    num_ref_idx_l1_default_active_minus1: u8,
    init_qp_minus26: i8,
    uc_num_delta_pocs_of_ref_rps_idx: u8,
    w_num_bits_for_short_term_rps_in_slice: u16,
    reserved_bits2: u16,
    coding_param_tool_flags: u32,
    coding_setting_picture_property_flags: u32,
    pps_cb_qp_offset: i8,
    pps_cr_qp_offset: i8,
    num_tile_columns_minus1: u8,
    num_tile_rows_minus1: u8,
    column_width_minus1: [u16; 19],
    row_height_minus1: [u16; 21],
    diff_cu_qp_delta_depth: u8,
    pps_beta_offset_div2: i8,
    pps_tc_offset_div2: i8,
    log2_parallel_merge_level_minus2: u8,
    curr_pic_order_cnt_val: i32,
    ref_pic_list: [u8; 15],
    reserved_bits5: u8,
    pic_order_cnt_val_list: [i32; 15],
    ref_pic_set_st_curr_before: [u8; 8],
    ref_pic_set_st_curr_after: [u8; 8],
    ref_pic_set_lt_curr: [u8; 8],
    reserved_bits6: u16,
    reserved_bits7: u16,
    status_report_feedback_number: u32,
}
const _: () = assert!(std::mem::size_of::<PicParamsHevc>() == 232);

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct QmatrixHevc {
    lists0: [[u8; 16]; 6],
    lists1: [[u8; 64]; 6],
    lists2: [[u8; 64]; 6],
    lists3: [[u8; 64]; 2],
    dc_id2: [u8; 6],
    dc_id3: [u8; 2],
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct SliceHevcShort {
    location: u32,
    bytes: u32,
    bad_slice_chopping: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RefKind { None, Short, Long }

struct DpbPic {
    surface: Arc<Surface>,
    poc: i32,
    reference: RefKind,
    output: bool,
    latency: u32,
    ts_ms: i64,
    started_ns: i64,
    done_ns: i64,
}

/// One configuration of the hardware decoder: the decoder object and its texture array.
struct Instance {
    decoder: ID3D11VideoDecoder,
    width: u32,
    height: u32,
    pool: Vec<Arc<Surface>>,
    views: Vec<ID3D11VideoDecoderOutputView>,
    /// The array can't be shader-read: each output is copied (on the GPU) into a drawable texture.
    copy_out: bool,
    display_pool: Vec<Arc<Surface>>,
    crop: [u32; 4],
    display: (u32, u32),
    color: ColorSpace,
}

pub(crate) struct HevcDxva {
    gpu: Arc<Gpu>,
    sps: [Option<Arc<Sps>>; 16],
    pps: Vec<Option<Arc<Pps>>>,
    inst: Option<Instance>,
    dpb: Vec<DpbPic>,
    poc_tid0: i32,
    /// The next IRAP starts a new coded video sequence (start, flush, end of sequence).
    no_rasl_next: bool,
    skip_rasl: bool,
    need_irap: bool,
    report: u32,
    probe: Option<ReadyProbe>,
    bitstream: Vec<u8>,
    slices: Vec<SliceHevcShort>,
}

impl HevcDxva {
    pub(crate) fn supported(gpu: &Gpu) -> bool {
        gpu.supports_decode_profile(&D3D11_DECODER_PROFILE_HEVC_VLD_MAIN)
    }

    pub(crate) fn new(gpu: Arc<Gpu>, measure: bool) -> windows::core::Result<Self> {
        if gpu.video().is_none() {
            return Err(fail("the device has no video support"));
        }
        let probe = if measure { Some(ReadyProbe::new(gpu.device())?) } else { None };
        Ok(HevcDxva {
            gpu,
            sps: Default::default(),
            pps: vec![None; 64],
            inst: None,
            dpb: Vec::new(),
            poc_tid0: 0,
            no_rasl_next: true,
            skip_rasl: false,
            need_irap: true,
            report: 0,
            probe,
            bitstream: Vec::with_capacity(1 << 20),
            slices: Vec::with_capacity(16),
        })
    }

    fn ensure_instance(&mut self, sps: &Sps, out: &mut Vec<VideoFrame>) -> Result<(), DecodeError> {
        let need = (sps.max_dec_pic_buffering as usize + 6).clamp(8, 32);
        if let Some(i) = &mut self.inst {
            if i.width == sps.width && i.height == sps.height && i.pool.len() >= need {
                // Same size: the crop and colour description may still have changed.
                i.crop = [sps.crop_left, sps.crop_top, sps.width - sps.crop_right, sps.height - sps.crop_bottom];
                i.display = (sps.display_width(), sps.display_height());
                i.color = ColorSpace::from_vui(sps.matrix_coeffs, sps.full_range, sps.display_height());
                return Ok(());
            }
        }
        // A new picture size: show what's still waiting, then start over with a decoder for it.
        self.bump_all(out);
        self.dpb.clear();
        self.inst = None;
        let inst = self.create_instance(sps, need).map_err(|e| DecodeError::Fatal(format!("HEVC decoder setup {}x{}: {e}", sps.width, sps.height)))?;
        self.inst = Some(inst);
        Ok(())
    }

    fn create_instance(&self, sps: &Sps, n: usize) -> windows::core::Result<Instance> {
        let (vd, _) = self.gpu.video().ok_or_else(|| fail("no video device"))?;
        let device = self.gpu.device();
        let desc = D3D11_VIDEO_DECODER_DESC {
            Guid: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
            SampleWidth: sps.width,
            SampleHeight: sps.height,
            OutputFormat: DXGI_FORMAT_NV12,
        };
        let count = unsafe { vd.GetVideoDecoderConfigCount(&desc)? };
        let mut chosen = None;
        for i in 0..count {
            let mut c = D3D11_VIDEO_DECODER_CONFIG::default();
            unsafe { vd.GetVideoDecoderConfig(&desc, i, &mut c)? };
            // For HEVC, ConfigBitstreamRaw 1 is the short slice format (DXVA_Slice_HEVC_Short): the decoder parses
            // slice headers itself (as ffmpeg's d3d11va does).
            if (c.ConfigBitstreamRaw == 1 || c.ConfigBitstreamRaw == 2) && (c.guidConfigBitstreamEncryption == DXVA_NO_ENCRYPT || c.guidConfigBitstreamEncryption == GUID::zeroed()) {
                chosen = Some(c);
                break;
            }
        }
        let config = chosen.ok_or_else(|| fail("the GPU has no short-slice HEVC decoder configuration"))?;
        let decoder = unsafe { vd.CreateVideoDecoder(&desc, &config)? };

        // Surfaces aligned to 128 (some drivers need it for HEVC).
        let tw = (sps.width + 127) & !127;
        let th = (sps.height + 127) & !127;
        let mut tdesc = D3D11_TEXTURE2D_DESC {
            Width: tw,
            Height: th,
            MipLevels: 1,
            ArraySize: n as u32,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_DECODER.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        let mut copy_out = false;
        if unsafe { device.CreateTexture2D(&tdesc, None, Some(&mut tex)) }.is_err() {
            tdesc.BindFlags = D3D11_BIND_DECODER.0 as u32;
            unsafe { device.CreateTexture2D(&tdesc, None, Some(&mut tex))? };
            copy_out = true;
        }
        let tex = tex.ok_or_else(|| fail("no decoder texture"))?;
        let mut pool = Vec::with_capacity(n);
        let mut views = Vec::with_capacity(n);
        for i in 0..n as u32 {
            let vdesc = D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC {
                DecodeProfile: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
                ViewDimension: D3D11_VDOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VDOV { ArraySlice: i } },
            };
            let mut v = None;
            unsafe { vd.CreateVideoDecoderOutputView(&tex, &vdesc, Some(&mut v))? };
            views.push(v.ok_or_else(|| fail("no output view"))?);
            let surface = if copy_out {
                // Placeholder views on a tiny texture: these surfaces are never drawn directly.
                let s = Surface::standalone(device, 2, 2)?;
                Surface { texture: tex.clone(), slice: i, srv_y: s.srv_y, srv_uv: s.srv_uv, tex_width: tw, tex_height: th, _sample: None }
            } else {
                Surface::new(device, tex.clone(), i, None)?
            };
            pool.push(Arc::new(surface));
        }
        Ok(Instance {
            decoder,
            width: sps.width,
            height: sps.height,
            pool,
            views,
            copy_out,
            display_pool: Vec::new(),
            crop: [sps.crop_left, sps.crop_top, sps.width - sps.crop_right, sps.height - sps.crop_bottom],
            display: (sps.display_width(), sps.display_height()),
            color: ColorSpace::from_vui(sps.matrix_coeffs, sps.full_range, sps.display_height()),
        })
    }

    fn frame_of(&mut self, src: &Arc<Surface>, ts_ms: i64, started_ns: i64, done_ns: i64) -> Option<VideoFrame> {
        let inst = self.inst.as_mut()?;
        let surface = if inst.copy_out {
            // Copy into a free drawable texture (GPU only).
            let free = inst.display_pool.iter().find(|s| Arc::strong_count(s) == 1).cloned();
            let dst = match free {
                Some(s) => s,
                None => {
                    let s = Arc::new(Surface::standalone(self.gpu.device(), inst.width, inst.height).ok()?);
                    if inst.display_pool.len() < 8 { inst.display_pool.push(s.clone()); }
                    s
                }
            };
            let bx = D3D11_BOX { left: 0, top: 0, front: 0, right: inst.width & !1, bottom: inst.height & !1, back: 1 };
            unsafe {
                self.gpu.context().CopySubresourceRegion(&dst.texture, 0, 0, 0, 0, &src.texture, src.slice, Some(&bx));
            }
            dst
        } else {
            src.clone()
        };
        let (tw, th) = (surface.tex_width as f32, surface.tex_height as f32);
        let c = inst.crop;
        Some(VideoFrame {
            uv_rect: [c[0] as f32 / tw, c[1] as f32 / th, c[2] as f32 / tw, c[3] as f32 / th],
            surface,
            width: inst.display.0,
            height: inst.display.1,
            color: inst.color,
            timestamp_ms: ts_ms,
            decode_start_ns: started_ns,
            decode_done_ns: done_ns,
            published_ns: 0,
            decoder: "D3D11 HEVC (hardware)",
        })
    }

    /// Output the waiting picture with the lowest POC.
    fn bump(&mut self, out: &mut Vec<VideoFrame>) -> bool {
        let Some(i) = (0..self.dpb.len()).filter(|&i| self.dpb[i].output).min_by_key(|&i| self.dpb[i].poc) else { return false };
        self.dpb[i].output = false;
        let (surface, ts, started, done) = { let p = &self.dpb[i]; (p.surface.clone(), p.ts_ms, p.started_ns, p.done_ns) };
        if let Some(f) = self.frame_of(&surface, ts, started, done) {
            out.push(f);
        }
        self.dpb.retain(|p| p.output || p.reference != RefKind::None);
        true
    }

    fn bump_all(&mut self, out: &mut Vec<VideoFrame>) {
        while self.bump(out) {}
    }

    fn decode_picture(&mut self, slices: &[&[u8]], ts_ms: i64, out: &mut Vec<VideoFrame>) -> Result<(), DecodeError> {
        let first = slices[0];
        let t = nal_type(first);
        let (sh, sps, pps) = parse_slice_header(first, |id| {
            let pps = self.pps.get(id as usize)?.clone()?;
            let sps = self.sps.get(pps.sps_id as usize)?.clone()?;
            Some((sps, pps))
        })
        .map_err(DecodeError::NeedKey)?;
        if !sh.first_slice_in_pic {
            return Err(DecodeError::NeedKey("picture starts without its first slice".into()));
        }
        if sps.chroma_format_idc != 1 || sps.bit_depth_luma != 8 || sps.bit_depth_chroma != 8 {
            return Err(DecodeError::Fatal(format!("unsupported HEVC format (profile {}, chroma {}, {} bit)", sps.profile_idc, sps.chroma_format_idc, sps.bit_depth_luma)));
        }

        let irap = is_irap(t);
        let no_rasl = irap && (is_idr(t) || is_bla(t) || self.no_rasl_next);
        if irap {
            self.need_irap = false;
            self.skip_rasl = no_rasl;
            self.no_rasl_next = false;
        } else if self.need_irap {
            return Err(DecodeError::NeedKey("waiting for a keyframe".into()));
        }
        if is_rasl(t) && self.skip_rasl {
            return Ok(()); // its references were never decoded
        }

        self.ensure_instance(&sps, out)?;

        // Picture order count (8.3.1).
        let max_lsb = 1i32 << sps.log2_max_poc_lsb;
        let lsb = sh.poc_lsb as i32;
        let msb = if no_rasl {
            0
        } else {
            let prev_lsb = self.poc_tid0 & (max_lsb - 1);
            let prev_msb = self.poc_tid0 - prev_lsb;
            if lsb < prev_lsb && prev_lsb - lsb >= max_lsb / 2 {
                prev_msb + max_lsb
            } else if lsb > prev_lsb && lsb - prev_lsb > max_lsb / 2 {
                prev_msb - max_lsb
            } else {
                prev_msb
            }
        };
        let poc = msb + lsb;
        if temporal_id(first) == 0 && !is_rasl(t) && !is_radl(t) && !is_slnr(t) {
            self.poc_tid0 = poc;
        }

        // A new coded video sequence: what's waiting is shown (or dropped), nothing is a reference any more.
        if no_rasl {
            if sh.no_output_of_prior_pics {
                for p in &mut self.dpb { p.output = false; }
            }
            self.bump_all(out);
            self.dpb.clear();
        }

        // Reference picture set (8.3.2): mark the DPB, and find the current picture's references.
        let mut st_before: Vec<usize> = Vec::new();
        let mut st_after: Vec<usize> = Vec::new();
        let mut lt_curr: Vec<usize> = Vec::new();
        let mut missing = 0;
        if !is_idr(t) && !self.dpb.is_empty() {
            let mut keep = vec![RefKind::None; self.dpb.len()];
            for &(plsb, msb_present, cycle, used) in &sh.lt {
                let target = if msb_present { poc - (cycle as i32) * max_lsb - (poc & (max_lsb - 1)) + plsb as i32 } else { plsb as i32 };
                let found = self.dpb.iter().position(|p| {
                    p.reference != RefKind::None && if msb_present { p.poc == target } else { (p.poc & (max_lsb - 1)) == target }
                });
                match found {
                    Some(i) => {
                        keep[i] = RefKind::Long;
                        if used { lt_curr.push(i); }
                    }
                    None => if used { missing += 1 },
                }
            }
            let rps = &sh.st_rps;
            for (k, &d) in rps.delta_s0.iter().enumerate() {
                match self.dpb.iter().position(|p| p.reference == RefKind::Short && p.poc == poc + d) {
                    Some(i) if keep[i] != RefKind::Long => {
                        keep[i] = RefKind::Short;
                        if rps.used_s0[k] { st_before.push(i); }
                    }
                    _ => if rps.used_s0[k] { missing += 1 },
                }
            }
            for (k, &d) in rps.delta_s1.iter().enumerate() {
                match self.dpb.iter().position(|p| p.reference == RefKind::Short && p.poc == poc + d) {
                    Some(i) if keep[i] != RefKind::Long => {
                        keep[i] = RefKind::Short;
                        if rps.used_s1[k] { st_after.push(i); }
                    }
                    _ => if rps.used_s1[k] { missing += 1 },
                }
            }
            for (p, k) in self.dpb.iter_mut().zip(keep) {
                p.reference = k;
            }
        } else {
            for p in &mut self.dpb { p.reference = RefKind::None; }
        }
        if missing > 0 && !irap {
            // A lost picture: decoding on would smear until the next keyframe. Wait for it instead.
            self.need_irap = true;
            return Err(DecodeError::NeedKey(format!("{missing} reference picture(s) missing")));
        }

        // Make room (C.5.2.2): drop pictures no longer needed; show waiting ones while there are too many.
        // (Indices into the DPB are rebuilt after this, as entries move.)
        let curr_refs: Vec<(usize, u8)> = st_before.iter().map(|&i| (i, 0)).chain(st_after.iter().map(|&i| (i, 1))).chain(lt_curr.iter().map(|&i| (i, 2))).collect();
        let ref_surfaces: Vec<(Arc<Surface>, u8)> = curr_refs.iter().map(|&(i, k)| (self.dpb[i].surface.clone(), k)).collect();
        self.dpb.retain(|p| p.output || p.reference != RefKind::None);
        while self.dpb.iter().filter(|p| p.output).count() > sps.max_num_reorder as usize || self.dpb.len() >= sps.max_dec_pic_buffering.max(1) as usize + 1 {
            if !self.bump(out) { break; }
        }

        // A free surface: not in the DPB and not held by a frame.
        let inst = self.inst.as_ref().unwrap();
        let Some(slot) = (0..inst.pool.len()).find(|&i| Arc::strong_count(&inst.pool[i]) == 1) else {
            return Err(DecodeError::NeedKey("no free decoder surface (frames held too long)".into()));
        };
        let surface = inst.pool[slot].clone();

        // Picture parameters.
        let mut pp: PicParamsHevc = unsafe { std::mem::zeroed() };
        pp.pic_width_in_min_cbs_y = (sps.width >> sps.log2_min_cb) as u16;
        pp.pic_height_in_min_cbs_y = (sps.height >> sps.log2_min_cb) as u16;
        pp.format_and_sequence_info_flags = (sps.chroma_format_idc as u16)
            | ((sps.separate_colour_plane as u16) << 2)
            | (((sps.bit_depth_luma - 8) as u16) << 3)
            | (((sps.bit_depth_chroma - 8) as u16) << 6)
            | (((sps.log2_max_poc_lsb - 4) as u16) << 9);
        pp.curr_pic = slot as u8;
        pp.sps_max_dec_pic_buffering_minus1 = (sps.max_dec_pic_buffering - 1) as u8;
        pp.log2_min_luma_coding_block_size_minus3 = (sps.log2_min_cb - 3) as u8;
        pp.log2_diff_max_min_luma_coding_block_size = sps.log2_diff_max_min_cb as u8;
        pp.log2_min_transform_block_size_minus2 = (sps.log2_min_tb - 2) as u8;
        pp.log2_diff_max_min_transform_block_size = sps.log2_diff_max_min_tb as u8;
        pp.max_transform_hierarchy_depth_inter = sps.max_th_depth_inter as u8;
        pp.max_transform_hierarchy_depth_intra = sps.max_th_depth_intra as u8;
        pp.num_short_term_ref_pic_sets = sps.st_rps.len() as u8;
        pp.num_long_term_ref_pics_sps = sps.lt_ref_pic_poc_lsb_sps.len() as u8;
        pp.num_ref_idx_l0_default_active_minus1 = (pps.num_ref_idx_l0_default - 1) as u8;
        pp.num_ref_idx_l1_default_active_minus1 = (pps.num_ref_idx_l1_default - 1) as u8;
        pp.init_qp_minus26 = pps.init_qp_minus26 as i8;
        if !sh.short_term_ref_pic_set_sps_flag && !is_idr(t) {
            pp.uc_num_delta_pocs_of_ref_rps_idx = sh.st_rps.ref_num_delta_pocs as u8;
            pp.w_num_bits_for_short_term_rps_in_slice = sh.st_rps_bits as u16;
        }
        let pcm = sps.pcm;
        pp.coding_param_tool_flags = (sps.scaling_list_enabled as u32)
            | ((sps.amp as u32) << 1)
            | ((sps.sao as u32) << 2)
            | ((pcm as u32) << 3)
            | (if pcm { (sps.pcm_bit_depth_luma - 1) << 4 } else { 0 })
            | (if pcm { (sps.pcm_bit_depth_chroma - 1) << 8 } else { 0 })
            | (if pcm { (sps.log2_min_pcm_cb - 3) << 12 } else { 0 })
            | (if pcm { sps.log2_diff_max_min_pcm_cb << 14 } else { 0 })
            | ((sps.pcm_loop_filter_disabled as u32) << 16)
            | ((sps.long_term_refs_present as u32) << 17)
            | ((sps.temporal_mvp as u32) << 18)
            | ((sps.strong_intra_smoothing as u32) << 19)
            | ((pps.dependent_slice_segments as u32) << 20)
            | ((pps.output_flag_present as u32) << 21)
            | (pps.num_extra_slice_header_bits << 22)
            | ((pps.sign_data_hiding as u32) << 25)
            | ((pps.cabac_init_present as u32) << 26);
        pp.coding_setting_picture_property_flags = (pps.constrained_intra_pred as u32)
            | ((pps.transform_skip as u32) << 1)
            | ((pps.cu_qp_delta as u32) << 2)
            | ((pps.slice_chroma_qp_offsets_present as u32) << 3)
            | ((pps.weighted_pred as u32) << 4)
            | ((pps.weighted_bipred as u32) << 5)
            | ((pps.transquant_bypass as u32) << 6)
            | ((pps.tiles as u32) << 7)
            | ((pps.entropy_coding_sync as u32) << 8)
            | ((pps.uniform_spacing as u32) << 9)
            | (((pps.tiles && pps.loop_filter_across_tiles) as u32) << 10)
            | ((pps.loop_filter_across_slices as u32) << 11)
            | ((pps.deblocking_override_enabled as u32) << 12)
            | ((pps.deblocking_disabled as u32) << 13)
            | ((pps.lists_modification_present as u32) << 14)
            | ((pps.slice_header_extension_present as u32) << 15)
            | ((irap as u32) << 16)
            | ((is_idr(t) as u32) << 17)
            | ((irap as u32) << 18);
        pp.pps_cb_qp_offset = pps.cb_qp_offset as i8;
        pp.pps_cr_qp_offset = pps.cr_qp_offset as i8;
        if pps.tiles {
            pp.num_tile_columns_minus1 = (pps.num_tile_columns - 1) as u8;
            pp.num_tile_rows_minus1 = (pps.num_tile_rows - 1) as u8;
            if !pps.uniform_spacing {
                let mut cw = pp.column_width_minus1;
                let mut rh = pp.row_height_minus1;
                let mut sum = 0;
                for (i, &w) in pps.column_width_minus1.iter().enumerate() { cw[i] = w as u16; sum += w + 1; }
                cw[pps.column_width_minus1.len()] = (sps.ctb_width().saturating_sub(sum).max(1) - 1) as u16;
                sum = 0;
                for (i, &h) in pps.row_height_minus1.iter().enumerate() { rh[i] = h as u16; sum += h + 1; }
                rh[pps.row_height_minus1.len()] = (sps.ctb_height().saturating_sub(sum).max(1) - 1) as u16;
                pp.column_width_minus1 = cw;
                pp.row_height_minus1 = rh;
            }
        }
        pp.diff_cu_qp_delta_depth = pps.diff_cu_qp_delta_depth as u8;
        pp.pps_beta_offset_div2 = pps.beta_offset_div2 as i8;
        pp.pps_tc_offset_div2 = pps.tc_offset_div2 as i8;
        pp.log2_parallel_merge_level_minus2 = (pps.log2_parallel_merge_level - 2) as u8;
        pp.curr_pic_order_cnt_val = poc;

        let mut rpl = [0xffu8; 15];
        let mut pocs = [0i32; 15];
        let mut n = 0;
        for p in self.dpb.iter().filter(|p| p.reference != RefKind::None) {
            if n == 15 { break; }
            rpl[n] = p.surface.slice as u8 | if p.reference == RefKind::Long { 0x80 } else { 0 };
            pocs[n] = p.poc;
            n += 1;
        }
        let index_of = |s: &Arc<Surface>| -> u8 {
            (0..n).find(|&i| (rpl[i] & 0x7f) as u32 == s.slice).map(|i| i as u8).unwrap_or(0xff)
        };
        let mut before = [0xffu8; 8];
        let mut after = [0xffu8; 8];
        let mut lt = [0xffu8; 8];
        let (mut nb, mut na, mut nl) = (0, 0, 0);
        for (s, k) in &ref_surfaces {
            let idx = index_of(s);
            match k {
                0 if nb < 8 => { before[nb] = idx; nb += 1; }
                1 if na < 8 => { after[na] = idx; na += 1; }
                2 if nl < 8 => { lt[nl] = idx; nl += 1; }
                _ => {}
            }
        }
        pp.ref_pic_list = rpl;
        pp.pic_order_cnt_val_list = pocs;
        pp.ref_pic_set_st_curr_before = before;
        pp.ref_pic_set_st_curr_after = after;
        pp.ref_pic_set_lt_curr = lt;
        self.report = self.report.wrapping_add(1).max(1);
        pp.status_report_feedback_number = self.report;

        let qm = if sps.scaling_list_enabled {
            let sl = pps.scaling_list.as_ref().or(sps.scaling_list.as_ref()).cloned().unwrap_or_default();
            let mut q: QmatrixHevc = unsafe { std::mem::zeroed() };
            for i in 0..6 {
                q.lists0[i].copy_from_slice(&sl.sl[0][i][..16]);
                q.lists1[i] = sl.sl[1][i];
                q.lists2[i] = sl.sl[2][i];
                q.dc_id2[i] = sl.dc[0][i];
            }
            for i in 0..2 {
                q.lists3[i] = sl.sl[3][i * 3];
                q.dc_id3[i] = sl.dc[1][i * 3];
            }
            Some(q)
        } else {
            None
        };

        // The slices, each behind a 3-byte start code, padded to 128 bytes.
        self.bitstream.clear();
        self.slices.clear();
        for s in slices {
            self.slices.push(SliceHevcShort { location: self.bitstream.len() as u32, bytes: s.len() as u32 + 3, bad_slice_chopping: 0 });
            self.bitstream.extend_from_slice(&[0, 0, 1]);
            self.bitstream.extend_from_slice(s);
        }
        let pad = (128 - self.bitstream.len() % 128) % 128;
        self.bitstream.resize(self.bitstream.len() + pad, 0);
        if let Some(last) = self.slices.last_mut() {
            last.bytes += pad as u32;
        }

        let started = now_ns();
        self.submit(slot, &pp, qm.as_ref())?;
        let done = self.probe.as_ref().map(|p| p.wait(&self.gpu, &surface.texture, surface.slice)).unwrap_or(0);

        self.dpb.push(DpbPic {
            surface,
            poc,
            reference: RefKind::Short,
            output: sh.pic_output,
            latency: 0,
            ts_ms,
            started_ns: started,
            done_ns: done,
        });
        // C.5.2.3: show pictures as soon as the reorder depth allows (at once for streams without B-frames).
        let max_latency = if sps.max_latency_increase_plus1 != 0 { sps.max_num_reorder + sps.max_latency_increase_plus1 - 1 } else { u32::MAX };
        for p in self.dpb.iter_mut() {
            if p.output && p.poc != poc { p.latency += 1; }
        }
        loop {
            let waiting = self.dpb.iter().filter(|p| p.output).count();
            let too_late = self.dpb.iter().any(|p| p.output && p.latency >= max_latency);
            if waiting > sps.max_num_reorder as usize || too_late {
                if !self.bump(out) { break; }
            } else {
                break;
            }
        }
        Ok(())
    }

    fn submit(&mut self, slot: usize, pp: &PicParamsHevc, qm: Option<&QmatrixHevc>) -> Result<(), DecodeError> {
        let gpu = self.gpu.clone();
        let (_, vc) = gpu.video().unwrap();
        let inst = self.inst.as_ref().unwrap();
        let dec = &inst.decoder;
        let view = &inst.views[slot];
        let fatal = |what: &str, e: windows::core::Error| DecodeError::Fatal(format!("{what}: {e}"));
        let mut tries = 0;
        let _lock = loop {
            let l = gpu.lock();
            match unsafe { vc.DecoderBeginFrame(dec, view, 0, None) } {
                Ok(()) => break l,
                Err(e) if e.code() == E_PENDING && tries < 200 => {
                    // The decoder is still busy with earlier work: let other threads at the device meanwhile.
                    drop(l);
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_micros(500));
                }
                Err(e) => return Err(fatal("DecoderBeginFrame", e)),
            }
        };
        unsafe {
            let mut descs: Vec<D3D11_VIDEO_DECODER_BUFFER_DESC> = Vec::with_capacity(4);
            let r = (|| -> Result<(), DecodeError> {
                Self::put(vc, dec, D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS, as_bytes(pp))?;
                descs.push(desc(D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS, std::mem::size_of::<PicParamsHevc>()));
                if let Some(q) = qm {
                    Self::put(vc, dec, D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX, as_bytes(q))?;
                    descs.push(desc(D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX, std::mem::size_of::<QmatrixHevc>()));
                }
                Self::put(vc, dec, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM, &self.bitstream)?;
                descs.push(desc(D3D11_VIDEO_DECODER_BUFFER_BITSTREAM, self.bitstream.len()));
                let sl = std::slice::from_raw_parts(self.slices.as_ptr() as *const u8, self.slices.len() * std::mem::size_of::<SliceHevcShort>());
                Self::put(vc, dec, D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, sl)?;
                descs.push(desc(D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, sl.len()));
                vc.SubmitDecoderBuffers(dec, &descs).map_err(|e| fatal("SubmitDecoderBuffers", e))
            })();
            let end = vc.DecoderEndFrame(dec);
            r?;
            end.map_err(|e| fatal("DecoderEndFrame", e))?;
        }
        Ok(())
    }

    unsafe fn put(vc: &ID3D11VideoContext, dec: &ID3D11VideoDecoder, ty: D3D11_VIDEO_DECODER_BUFFER_TYPE, data: &[u8]) -> Result<(), DecodeError> {
        let mut size = 0u32;
        let mut ptr = std::ptr::null_mut();
        vc.GetDecoderBuffer(dec, ty, &mut size, &mut ptr).map_err(|e| DecodeError::Fatal(format!("GetDecoderBuffer({}): {e}", ty.0)))?;
        let fits = data.len() <= size as usize;
        if fits {
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        }
        let _ = vc.ReleaseDecoderBuffer(dec, ty);
        if !fits {
            return Err(DecodeError::NeedKey(format!("decoder buffer {} too small ({} > {size})", ty.0, data.len())));
        }
        Ok(())
    }
}

fn desc(ty: D3D11_VIDEO_DECODER_BUFFER_TYPE, size: usize) -> D3D11_VIDEO_DECODER_BUFFER_DESC {
    D3D11_VIDEO_DECODER_BUFFER_DESC { BufferType: ty, DataSize: size as u32, ..Default::default() }
}

fn as_bytes<T: Copy>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}

impl Backend for HevcDxva {
    fn name(&self) -> &'static str { "D3D11 HEVC (hardware)" }
    fn hardware(&self) -> bool { true }

    fn decode(&mut self, au: &[u8], _keyframe: bool, ts_ms: i64, out: &mut Vec<VideoFrame>) -> Result<(), DecodeError> {
        let mut pic: Vec<&[u8]> = Vec::with_capacity(4);
        let mut pending: VecDeque<Vec<&[u8]>> = VecDeque::new();
        for nal in crate::bits::nals(au) {
            if nal.len() < 3 { continue; }
            let t = nal_type(nal);
            match t {
                NAL_SPS => match parse_sps(nal) {
                    Ok(s) => { let id = s.id as usize; self.sps[id] = Some(Arc::new(s)); }
                    Err(e) => return Err(DecodeError::NeedKey(format!("SPS: {e}"))),
                },
                NAL_PPS => match parse_pps(nal) {
                    Ok(p) => { let id = p.id as usize; self.pps[id] = Some(Arc::new(p)); }
                    Err(e) => return Err(DecodeError::NeedKey(format!("PPS: {e}"))),
                },
                NAL_EOS | NAL_EOB => self.no_rasl_next = true,
                0..=9 | 16..=21 => {
                    // A new picture starts at a slice with first_slice_segment_in_pic_flag.
                    if nal[2] & 0x80 != 0 && !pic.is_empty() {
                        pending.push_back(std::mem::take(&mut pic));
                    }
                    pic.push(nal);
                }
                _ => {}
            }
        }
        if !pic.is_empty() {
            pending.push_back(pic);
        }
        for p in pending {
            self.decode_picture(&p, ts_ms, out)?;
        }
        Ok(())
    }

    fn flush(&mut self) {
        self.dpb.clear();
        self.need_irap = true;
        self.no_rasl_next = true;
        self.skip_rasl = false;
        self.poc_tid0 = 0;
    }

    fn drain(&mut self, out: &mut Vec<VideoFrame>) {
        self.bump_all(out);
    }
}

// The decoder objects are used from the decoder thread only.
unsafe impl Send for HevcDxva {}
