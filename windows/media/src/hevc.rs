//! H.265 parameter set and slice segment header parsing: what a DXVA (D3D11 video) decoder needs from the
//! host, which does everything above the slice data itself (POC, reference picture sets, the DPB).
//!
//! Main profile (8-bit 4:2:0) only; range/screen extensions are rejected.

use std::sync::Arc;

use crate::bits::{ceil_log2, rbsp, BitReader};

pub const NAL_RASL_N: u8 = 8;
pub const NAL_RASL_R: u8 = 9;
pub const NAL_RADL_N: u8 = 6;
pub const NAL_RADL_R: u8 = 7;
pub const NAL_IDR_W_RADL: u8 = 19;
pub const NAL_IDR_N_LP: u8 = 20;
pub const NAL_SPS: u8 = 33;
pub const NAL_PPS: u8 = 34;
pub const NAL_EOS: u8 = 36;
pub const NAL_EOB: u8 = 37;

pub fn nal_type(nal: &[u8]) -> u8 { (nal[0] >> 1) & 0x3f }
pub fn temporal_id(nal: &[u8]) -> u8 { if nal.len() > 1 { (nal[1] & 7).saturating_sub(1) } else { 0 } }
pub fn is_irap(t: u8) -> bool { (16..=23).contains(&t) }
pub fn is_idr(t: u8) -> bool { t == NAL_IDR_W_RADL || t == NAL_IDR_N_LP }
pub fn is_bla(t: u8) -> bool { (16..=18).contains(&t) }
pub fn is_rasl(t: u8) -> bool { t == NAL_RASL_N || t == NAL_RASL_R }
pub fn is_radl(t: u8) -> bool { t == NAL_RADL_N || t == NAL_RADL_R }
/// Sub-layer non-reference picture (the _N types below 16).
pub fn is_slnr(t: u8) -> bool { t <= 14 && t % 2 == 0 }

pub type ParseResult<T> = Result<T, String>;

#[derive(Clone, Debug, Default)]
pub struct StRps {
    /// Negative deltas (closest first), and whether each is used by the current picture.
    pub delta_s0: Vec<i32>,
    pub used_s0: Vec<bool>,
    pub delta_s1: Vec<i32>,
    pub used_s1: Vec<bool>,
    /// For DXVA: NumDeltaPocs of the RPS this one was predicted from (0 if coded explicitly).
    pub ref_num_delta_pocs: u32,
}

impl StRps {
    pub fn num_delta_pocs(&self) -> usize { self.delta_s0.len() + self.delta_s1.len() }
}

/// Scaling lists kept in coded (up-right diagonal) order, which is what DXVA's Qmatrix wants.
#[derive(Clone, Debug)]
pub struct ScalingList {
    pub sl: [[[u8; 64]; 6]; 4],
    pub dc: [[u8; 6]; 2], // size id 2, 3
}

const DEFAULT_INTRA: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19, 20, 21, 20, 19, 21, 24, 22, 22, 24,
    24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35, 35, 31, 29, 36, 41, 44, 41, 36, 47, 54, 54, 47, 65, 70, 65, 88, 88, 115,
];
const DEFAULT_INTER: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20, 20, 20, 20, 20, 20, 24, 24, 24, 24,
    24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28, 28, 28, 28, 33, 33, 33, 33, 33, 41, 41, 41, 41, 54, 54, 54, 71, 71, 91,
];

impl Default for ScalingList {
    fn default() -> Self {
        let mut s = ScalingList { sl: [[[16; 64]; 6]; 4], dc: [[16; 6]; 2] };
        for size in 1..4 {
            for m in 0..6 {
                s.sl[size][m] = if m < 3 { DEFAULT_INTRA } else { DEFAULT_INTER };
            }
        }
        s
    }
}

fn scaling_list_data(r: &mut BitReader) -> ParseResult<ScalingList> {
    let mut s = ScalingList::default();
    for size in 0..4usize {
        let step = if size == 3 { 3 } else { 1 };
        let mut m = 0usize;
        while m < 6 {
            let coef_num = 64.min(1 << (4 + (size << 1)));
            if !r.u1() {
                let delta = r.ue() as usize * step;
                if delta > m {
                    return Err("bad scaling_list_pred_matrix_id_delta".into());
                }
                if delta == 0 {
                    // Default list.
                    s.sl[size][m] = if size == 0 { [16; 64] } else if m < 3 { DEFAULT_INTRA } else { DEFAULT_INTER };
                    if size > 1 { s.dc[size - 2][m] = 16; }
                } else {
                    let rm = m - delta;
                    s.sl[size][m] = s.sl[size][rm];
                    if size > 1 { s.dc[size - 2][m] = s.dc[size - 2][rm]; }
                }
            } else {
                let mut next: i32 = 8;
                if size > 1 {
                    let dc = r.se() + 8;
                    next = dc;
                    s.dc[size - 2][m] = dc as u8;
                }
                for i in 0..coef_num {
                    let d = r.se();
                    next = (next + d + 256).rem_euclid(256);
                    s.sl[size][m][i] = next as u8;
                }
            }
            m += step;
        }
    }
    // For size id 3 only matrices 0 and 3 are coded; the chroma ones (1,2,4,5) copy them (4:2:0 never uses them).
    for m in [1, 2] { s.sl[3][m] = s.sl[3][0]; s.dc[1][m] = s.dc[1][0]; }
    for m in [4, 5] { s.sl[3][m] = s.sl[3][3]; s.dc[1][m] = s.dc[1][3]; }
    Ok(s)
}

fn st_ref_pic_set(r: &mut BitReader, idx: usize, num_sets: usize, sets: &[StRps]) -> ParseResult<StRps> {
    let inter = idx != 0 && r.u1();
    let mut out = StRps::default();
    if inter {
        let delta_idx = if idx == num_sets { r.ue() as usize + 1 } else { 1 };
        if delta_idx > idx {
            return Err("bad delta_idx_minus1".into());
        }
        let rf = &sets[idx - delta_idx];
        let sign = r.u1();
        let abs = r.ue() as i32 + 1;
        let delta_rps = if sign { -abs } else { abs };
        let n = rf.num_delta_pocs();
        let mut used = vec![false; n + 1];
        let mut use_delta = vec![true; n + 1];
        for j in 0..=n {
            used[j] = r.u1();
            if !used[j] {
                use_delta[j] = r.u1();
            }
        }
        let nn = rf.delta_s0.len();
        let np = rf.delta_s1.len();
        // (7-61)
        for j in (0..np).rev() {
            let d = rf.delta_s1[j] + delta_rps;
            if d < 0 && use_delta[nn + j] {
                out.delta_s0.push(d);
                out.used_s0.push(used[nn + j]);
            }
        }
        if delta_rps < 0 && use_delta[n] {
            out.delta_s0.push(delta_rps);
            out.used_s0.push(used[n]);
        }
        for j in 0..nn {
            let d = rf.delta_s0[j] + delta_rps;
            if d < 0 && use_delta[j] {
                out.delta_s0.push(d);
                out.used_s0.push(used[j]);
            }
        }
        // (7-62)
        for j in (0..nn).rev() {
            let d = rf.delta_s0[j] + delta_rps;
            if d > 0 && use_delta[j] {
                out.delta_s1.push(d);
                out.used_s1.push(used[j]);
            }
        }
        if delta_rps > 0 && use_delta[n] {
            out.delta_s1.push(delta_rps);
            out.used_s1.push(used[n]);
        }
        for j in 0..np {
            let d = rf.delta_s1[j] + delta_rps;
            if d > 0 && use_delta[nn + j] {
                out.delta_s1.push(d);
                out.used_s1.push(used[nn + j]);
            }
        }
        out.ref_num_delta_pocs = n as u32;
    } else {
        let neg = r.ue() as usize;
        let pos = r.ue() as usize;
        if neg > 16 || pos > 16 {
            return Err("too many pictures in an RPS".into());
        }
        let mut poc = 0;
        for _ in 0..neg {
            poc -= r.ue() as i32 + 1;
            out.delta_s0.push(poc);
            out.used_s0.push(r.u1());
        }
        poc = 0;
        for _ in 0..pos {
            poc += r.ue() as i32 + 1;
            out.delta_s1.push(poc);
            out.used_s1.push(r.u1());
        }
    }
    if out.num_delta_pocs() > 16 {
        return Err("RPS too large".into());
    }
    Ok(out)
}

fn profile_tier_level(r: &mut BitReader, max_sub_layers_minus1: u32) -> u32 {
    r.skip(2 + 1);
    let profile_idc = r.u(5);
    r.skip(32 + 48 + 8); // compatibility flags, constraint flags, level
    let mut sub_profile = [false; 8];
    let mut sub_level = [false; 8];
    for i in 0..max_sub_layers_minus1 as usize {
        sub_profile[i] = r.u1();
        sub_level[i] = r.u1();
    }
    if max_sub_layers_minus1 > 0 {
        for _ in max_sub_layers_minus1..8 {
            r.skip(2);
        }
    }
    for i in 0..max_sub_layers_minus1 as usize {
        if sub_profile[i] { r.skip(88); }
        if sub_level[i] { r.skip(8); }
    }
    profile_idc
}

#[derive(Clone, Debug)]
pub struct Sps {
    pub id: u32,
    pub profile_idc: u32,
    pub chroma_format_idc: u32,
    pub separate_colour_plane: bool,
    pub width: u32,
    pub height: u32,
    /// Conformance window in luma samples.
    pub crop_left: u32,
    pub crop_right: u32,
    pub crop_top: u32,
    pub crop_bottom: u32,
    pub bit_depth_luma: u32,
    pub bit_depth_chroma: u32,
    pub log2_max_poc_lsb: u32,
    pub max_dec_pic_buffering: u32,
    pub max_num_reorder: u32,
    pub max_latency_increase_plus1: u32,
    pub log2_min_cb: u32,
    pub log2_diff_max_min_cb: u32,
    pub log2_min_tb: u32,
    pub log2_diff_max_min_tb: u32,
    pub max_th_depth_inter: u32,
    pub max_th_depth_intra: u32,
    pub scaling_list_enabled: bool,
    pub scaling_list: Option<ScalingList>,
    pub amp: bool,
    pub sao: bool,
    pub pcm: bool,
    pub pcm_bit_depth_luma: u32,
    pub pcm_bit_depth_chroma: u32,
    pub log2_min_pcm_cb: u32,
    pub log2_diff_max_min_pcm_cb: u32,
    pub pcm_loop_filter_disabled: bool,
    pub st_rps: Vec<StRps>,
    pub long_term_refs_present: bool,
    pub lt_ref_pic_poc_lsb_sps: Vec<u32>,
    pub used_by_curr_pic_lt_sps: Vec<bool>,
    pub temporal_mvp: bool,
    pub strong_intra_smoothing: bool,
    /// VUI colour description (None: not signalled).
    pub matrix_coeffs: Option<u8>,
    pub full_range: bool,
}

impl Sps {
    pub fn ctb_log2(&self) -> u32 { self.log2_min_cb + self.log2_diff_max_min_cb }
    pub fn ctb_width(&self) -> u32 { (self.width + (1 << self.ctb_log2()) - 1) >> self.ctb_log2() }
    pub fn ctb_height(&self) -> u32 { (self.height + (1 << self.ctb_log2()) - 1) >> self.ctb_log2() }
    pub fn display_width(&self) -> u32 { self.width - self.crop_left - self.crop_right }
    pub fn display_height(&self) -> u32 { self.height - self.crop_top - self.crop_bottom }
}

pub fn parse_sps(nal: &[u8]) -> ParseResult<Sps> {
    let data = rbsp(nal.get(2..).unwrap_or(&[]), 4096);
    let mut r = BitReader::new(&data);
    r.skip(4); // vps id
    let max_sub_layers_minus1 = r.u(3);
    r.skip(1);
    let profile_idc = profile_tier_level(&mut r, max_sub_layers_minus1);
    let id = r.ue();
    if id > 15 {
        return Err("bad sps id".into());
    }
    let chroma_format_idc = r.ue();
    let separate_colour_plane = chroma_format_idc == 3 && r.u1();
    let width = r.ue();
    let height = r.ue();
    let (mut cl, mut cr, mut ct, mut cb) = (0, 0, 0, 0);
    if r.u1() {
        cl = r.ue();
        cr = r.ue();
        ct = r.ue();
        cb = r.ue();
    }
    // Offsets are in chroma units.
    let (sub_w, sub_h) = match chroma_format_idc { 1 => (2, 2), 2 => (2, 1), _ => (1, 1) };
    let bit_depth_luma = r.ue() + 8;
    let bit_depth_chroma = r.ue() + 8;
    let log2_max_poc_lsb = r.ue() + 4;
    if log2_max_poc_lsb > 16 {
        return Err("bad log2_max_pic_order_cnt_lsb".into());
    }
    let ordering_all = r.u1();
    let (mut dpb, mut reorder, mut latency) = (1, 0, 0);
    let first = if ordering_all { 0 } else { max_sub_layers_minus1 };
    for _ in first..=max_sub_layers_minus1 {
        dpb = r.ue() + 1;
        reorder = r.ue();
        latency = r.ue();
    }
    let log2_min_cb = r.ue() + 3;
    let log2_diff_max_min_cb = r.ue();
    let log2_min_tb = r.ue() + 2;
    let log2_diff_max_min_tb = r.ue();
    let max_th_depth_inter = r.ue();
    let max_th_depth_intra = r.ue();
    let scaling_list_enabled = r.u1();
    let mut scaling_list = None;
    if scaling_list_enabled {
        scaling_list = Some(if r.u1() { scaling_list_data(&mut r)? } else { ScalingList::default() });
    }
    let amp = r.u1();
    let sao = r.u1();
    let pcm = r.u1();
    let (mut pbl, mut pbc, mut lminpcm, mut ldiffpcm, mut pcmlf) = (0, 0, 0, 0, false);
    if pcm {
        pbl = r.u(4) + 1;
        pbc = r.u(4) + 1;
        lminpcm = r.ue() + 3;
        ldiffpcm = r.ue();
        pcmlf = r.u1();
    }
    let num_sets = r.ue() as usize;
    if num_sets > 64 {
        return Err("too many short-term RPS".into());
    }
    let mut st_rps = Vec::with_capacity(num_sets);
    for i in 0..num_sets {
        let s = st_ref_pic_set(&mut r, i, num_sets, &st_rps)?;
        st_rps.push(s);
    }
    let long_term_refs_present = r.u1();
    let mut lt_lsb = Vec::new();
    let mut lt_used = Vec::new();
    if long_term_refs_present {
        let n = r.ue();
        if n > 32 {
            return Err("too many long-term refs".into());
        }
        for _ in 0..n {
            lt_lsb.push(r.u(log2_max_poc_lsb));
            lt_used.push(r.u1());
        }
    }
    let temporal_mvp = r.u1();
    let strong_intra_smoothing = r.u1();
    let mut matrix_coeffs = None;
    let mut full_range = false;
    if r.u1() {
        // vui_parameters(): only up to the colour description is needed.
        if r.u1() {
            if r.u(8) == 255 {
                r.skip(32);
            }
        }
        if r.u1() {
            r.skip(1);
        }
        if r.u1() {
            r.skip(3);
            full_range = r.u1();
            if r.u1() {
                r.skip(16);
                matrix_coeffs = Some(r.u(8) as u8);
            }
        }
    }
    if r.overrun {
        return Err("SPS truncated".into());
    }
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err(format!("bad picture size {width}x{height}"));
    }
    // (Checked sums: each offset is a parsed value of any size.)
    let crop_fits = |a: u32, b: u32, unit: u32, size: u32| a.checked_add(b).and_then(|s| s.checked_mul(unit)).is_some_and(|s| s < size);
    if !crop_fits(cl, cr, sub_w, width) || !crop_fits(ct, cb, sub_h, height) {
        return Err("bad cropping window".into());
    }
    Ok(Sps {
        id,
        profile_idc,
        chroma_format_idc,
        separate_colour_plane,
        width,
        height,
        crop_left: cl * sub_w,
        crop_right: cr * sub_w,
        crop_top: ct * sub_h,
        crop_bottom: cb * sub_h,
        bit_depth_luma,
        bit_depth_chroma,
        log2_max_poc_lsb,
        max_dec_pic_buffering: dpb,
        max_num_reorder: reorder,
        max_latency_increase_plus1: latency,
        log2_min_cb,
        log2_diff_max_min_cb,
        log2_min_tb,
        log2_diff_max_min_tb,
        max_th_depth_inter,
        max_th_depth_intra,
        scaling_list_enabled,
        scaling_list,
        amp,
        sao,
        pcm,
        pcm_bit_depth_luma: pbl,
        pcm_bit_depth_chroma: pbc,
        log2_min_pcm_cb: lminpcm,
        log2_diff_max_min_pcm_cb: ldiffpcm,
        pcm_loop_filter_disabled: pcmlf,
        st_rps,
        long_term_refs_present,
        lt_ref_pic_poc_lsb_sps: lt_lsb,
        used_by_curr_pic_lt_sps: lt_used,
        temporal_mvp,
        strong_intra_smoothing,
        matrix_coeffs,
        full_range,
    })
}

#[derive(Clone, Debug)]
pub struct Pps {
    pub id: u32,
    pub sps_id: u32,
    pub dependent_slice_segments: bool,
    pub output_flag_present: bool,
    pub num_extra_slice_header_bits: u32,
    pub sign_data_hiding: bool,
    pub cabac_init_present: bool,
    pub num_ref_idx_l0_default: u32,
    pub num_ref_idx_l1_default: u32,
    pub init_qp_minus26: i32,
    pub constrained_intra_pred: bool,
    pub transform_skip: bool,
    pub cu_qp_delta: bool,
    pub diff_cu_qp_delta_depth: u32,
    pub cb_qp_offset: i32,
    pub cr_qp_offset: i32,
    pub slice_chroma_qp_offsets_present: bool,
    pub weighted_pred: bool,
    pub weighted_bipred: bool,
    pub transquant_bypass: bool,
    pub tiles: bool,
    pub entropy_coding_sync: bool,
    pub num_tile_columns: u32,
    pub num_tile_rows: u32,
    pub uniform_spacing: bool,
    pub column_width_minus1: Vec<u32>,
    pub row_height_minus1: Vec<u32>,
    pub loop_filter_across_tiles: bool,
    pub loop_filter_across_slices: bool,
    pub deblocking_override_enabled: bool,
    pub deblocking_disabled: bool,
    pub beta_offset_div2: i32,
    pub tc_offset_div2: i32,
    pub scaling_list: Option<ScalingList>,
    pub lists_modification_present: bool,
    pub log2_parallel_merge_level: u32,
    pub slice_header_extension_present: bool,
}

pub fn parse_pps(nal: &[u8]) -> ParseResult<Pps> {
    let data = rbsp(nal.get(2..).unwrap_or(&[]), 4096);
    let mut r = BitReader::new(&data);
    let id = r.ue();
    let sps_id = r.ue();
    if id > 63 || sps_id > 15 {
        return Err("bad pps id".into());
    }
    let dependent_slice_segments = r.u1();
    let output_flag_present = r.u1();
    let num_extra_slice_header_bits = r.u(3);
    let sign_data_hiding = r.u1();
    let cabac_init_present = r.u1();
    let l0 = r.ue() + 1;
    let l1 = r.ue() + 1;
    let init_qp_minus26 = r.se();
    let constrained_intra_pred = r.u1();
    let transform_skip = r.u1();
    let cu_qp_delta = r.u1();
    let diff_cu_qp_delta_depth = if cu_qp_delta { r.ue() } else { 0 };
    let cb_qp_offset = r.se();
    let cr_qp_offset = r.se();
    let slice_chroma_qp_offsets_present = r.u1();
    let weighted_pred = r.u1();
    let weighted_bipred = r.u1();
    let transquant_bypass = r.u1();
    let tiles = r.u1();
    let entropy_coding_sync = r.u1();
    let (mut cols, mut rows, mut uniform, mut lf_tiles) = (1, 1, true, false);
    let mut cw = Vec::new();
    let mut rh = Vec::new();
    if tiles {
        cols = r.ue() + 1;
        rows = r.ue() + 1;
        if cols > 19 || rows > 21 {
            return Err("too many tiles".into());
        }
        uniform = r.u1();
        if !uniform {
            for _ in 0..cols - 1 { cw.push(r.ue()); }
            for _ in 0..rows - 1 { rh.push(r.ue()); }
        }
        lf_tiles = r.u1();
    }
    let loop_filter_across_slices = r.u1();
    let (mut dov, mut ddis, mut beta, mut tc) = (false, false, 0, 0);
    if r.u1() {
        dov = r.u1();
        ddis = r.u1();
        if !ddis {
            beta = r.se();
            tc = r.se();
        }
    }
    let scaling_list = if r.u1() { Some(scaling_list_data(&mut r)?) } else { None };
    let lists_modification_present = r.u1();
    let log2_parallel_merge_level = r.ue() + 2;
    let slice_header_extension_present = r.u1();
    if r.overrun {
        return Err("PPS truncated".into());
    }
    Ok(Pps {
        id,
        sps_id,
        dependent_slice_segments,
        output_flag_present,
        num_extra_slice_header_bits,
        sign_data_hiding,
        cabac_init_present,
        num_ref_idx_l0_default: l0,
        num_ref_idx_l1_default: l1,
        init_qp_minus26,
        constrained_intra_pred,
        transform_skip,
        cu_qp_delta,
        diff_cu_qp_delta_depth,
        cb_qp_offset,
        cr_qp_offset,
        slice_chroma_qp_offsets_present,
        weighted_pred,
        weighted_bipred,
        transquant_bypass,
        tiles,
        entropy_coding_sync,
        num_tile_columns: cols,
        num_tile_rows: rows,
        uniform_spacing: uniform,
        column_width_minus1: cw,
        row_height_minus1: rh,
        loop_filter_across_tiles: lf_tiles,
        loop_filter_across_slices,
        deblocking_override_enabled: dov,
        deblocking_disabled: ddis,
        beta_offset_div2: beta,
        tc_offset_div2: tc,
        scaling_list,
        lists_modification_present,
        log2_parallel_merge_level,
        slice_header_extension_present,
    })
}

/// The start of a slice segment header: what POC and RPS derivation need.
#[derive(Clone, Debug, Default)]
pub struct SliceHeader {
    pub first_slice_in_pic: bool,
    pub no_output_of_prior_pics: bool,
    pub pps_id: u32,
    pub dependent: bool,
    pub slice_type: u32,
    pub pic_output: bool,
    pub poc_lsb: u32,
    pub short_term_ref_pic_set_sps_flag: bool,
    /// The RPS in use (from the SPS, or coded in the slice).
    pub st_rps: StRps,
    /// Bits of a slice-coded st_ref_pic_set() (DXVA's wNumBitsForShortTermRPSInSlice).
    pub st_rps_bits: u32,
    /// Long-term entries: (poc lsb, msb present, DeltaPocMsbCycleLt, used by curr).
    pub lt: Vec<(u32, bool, u32, bool)>,
}

pub fn parse_slice_header(nal: &[u8], sps_of_pps: impl Fn(u32) -> Option<(Arc<Sps>, Arc<Pps>)>) -> ParseResult<(SliceHeader, Arc<Sps>, Arc<Pps>)> {
    let t = nal_type(nal);
    // The header is short: unescape only its start.
    let data = rbsp(nal.get(2..).unwrap_or(&[]), 512);
    let mut r = BitReader::new(&data);
    let mut h = SliceHeader { first_slice_in_pic: r.u1(), pic_output: true, ..Default::default() };
    if is_irap(t) {
        h.no_output_of_prior_pics = r.u1();
    }
    h.pps_id = r.ue();
    let (sps, pps) = sps_of_pps(h.pps_id).ok_or_else(|| format!("slice refers to unknown PPS {}", h.pps_id))?;
    if !h.first_slice_in_pic {
        if pps.dependent_slice_segments {
            h.dependent = r.u1();
        }
        let ctbs = sps.ctb_width() * sps.ctb_height();
        r.skip(ceil_log2(ctbs) as usize);
    }
    if h.dependent {
        return Ok((h, sps, pps));
    }
    r.skip(pps.num_extra_slice_header_bits as usize);
    h.slice_type = r.ue();
    if pps.output_flag_present {
        h.pic_output = r.u1();
    }
    if sps.separate_colour_plane {
        r.skip(2);
    }
    if !is_idr(t) {
        h.poc_lsb = r.u(sps.log2_max_poc_lsb);
        h.short_term_ref_pic_set_sps_flag = r.u1();
        let n = sps.st_rps.len();
        if !h.short_term_ref_pic_set_sps_flag {
            let start = r.pos();
            h.st_rps = st_ref_pic_set(&mut r, n, n, &sps.st_rps)?;
            h.st_rps_bits = (r.pos() - start) as u32;
        } else {
            if n == 0 {
                return Err("slice uses an SPS RPS but there are none".into());
            }
            let idx = if n > 1 { r.u(ceil_log2(n as u32)) as usize } else { 0 };
            h.st_rps = sps.st_rps.get(idx).cloned().ok_or("bad short_term_ref_pic_set_idx")?;
            h.st_rps.ref_num_delta_pocs = 0;
        }
        if sps.long_term_refs_present {
            let nsps = sps.lt_ref_pic_poc_lsb_sps.len() as u32;
            let num_lt_sps = if nsps > 0 { r.ue() } else { 0 };
            let num_lt_pics = r.ue();
            if num_lt_sps > nsps || num_lt_sps + num_lt_pics > 32 {
                return Err("bad long-term ref count".into());
            }
            let mut prev_cycle = 0u32;
            for i in 0..num_lt_sps + num_lt_pics {
                let (lsb, used) = if i < num_lt_sps {
                    let idx = if nsps > 1 { r.u(ceil_log2(nsps)) as usize } else { 0 };
                    (sps.lt_ref_pic_poc_lsb_sps[idx.min(nsps as usize - 1)], sps.used_by_curr_pic_lt_sps[idx.min(nsps as usize - 1)])
                } else {
                    (r.u(sps.log2_max_poc_lsb), r.u1())
                };
                let msb_present = r.u1();
                let mut cycle = if msb_present { r.ue() } else { 0 };
                // (7-52)
                if i != 0 && i != num_lt_sps {
                    cycle += prev_cycle;
                }
                prev_cycle = cycle;
                h.lt.push((lsb, msb_present, cycle, used));
            }
        }
    }
    if r.overrun {
        return Err("slice header truncated".into());
    }
    Ok((h, sps, pps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_lists() {
        let s = ScalingList::default();
        assert_eq!(s.sl[0][0][0], 16);
        assert_eq!(s.sl[1][0][63], 115);
        assert_eq!(s.sl[2][4][63], 91);
    }
}
