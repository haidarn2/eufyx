//! Annex-B helpers: split an elementary stream into access units, spot keyframes, read the picture size.
//! (For local files and tests; streams from the core already arrive as access units.)

use eufy_core::api::VideoCodec;

use crate::bits::{nals, rbsp, BitReader};

/// One access unit of a file.
#[derive(Clone, Debug)]
pub struct AccessUnit {
    pub data: Vec<u8>,
    pub keyframe: bool,
}

fn nal_type(codec: VideoCodec, first: u8) -> u8 {
    match codec {
        VideoCodec::H265 => (first >> 1) & 0x3f,
        VideoCodec::H264 => first & 0x1f,
    }
}

fn starts_au(codec: VideoCodec, nal: &[u8]) -> bool {
    let t = nal_type(codec, nal[0]);
    match codec {
        // AUD, VPS/SPS/PPS, prefix SEI; or the first slice of a picture.
        VideoCodec::H265 => matches!(t, 35 | 32 | 33 | 34 | 39) || (t <= 31 && nal.len() > 2 && nal[2] & 0x80 != 0),
        // AUD, SPS, PPS, SEI; or a slice with first_mb_in_slice == 0 (its first bit is 1 in ue(v)).
        VideoCodec::H264 => matches!(t, 9 | 7 | 8 | 6) || ((t == 1 || t == 5) && nal.len() > 1 && nal[1] & 0x80 != 0),
    }
}

fn is_vcl(codec: VideoCodec, nal: &[u8]) -> bool {
    let t = nal_type(codec, nal[0]);
    match codec {
        VideoCodec::H265 => t <= 31,
        VideoCodec::H264 => (1..=5).contains(&t),
    }
}

fn is_key(codec: VideoCodec, nal: &[u8]) -> bool {
    let t = nal_type(codec, nal[0]);
    match codec {
        VideoCodec::H265 => (16..=23).contains(&t),
        VideoCodec::H264 => t == 5,
    }
}

/// Split a whole elementary stream into access units (each NAL re-emitted with a 4-byte start code).
pub fn split(codec: VideoCodec, stream: &[u8]) -> Vec<AccessUnit> {
    let mut out = Vec::new();
    let mut cur = AccessUnit { data: Vec::new(), keyframe: false };
    let mut has_vcl = false;
    for nal in nals(stream) {
        if nal.is_empty() { continue; }
        if has_vcl && starts_au(codec, nal) {
            out.push(std::mem::replace(&mut cur, AccessUnit { data: Vec::new(), keyframe: false }));
            has_vcl = false;
        }
        if is_vcl(codec, nal) {
            has_vcl = true;
            cur.keyframe |= is_key(codec, nal);
        }
        cur.data.extend_from_slice(&[0, 0, 0, 1]);
        cur.data.extend_from_slice(nal);
    }
    if has_vcl {
        out.push(cur);
    }
    out
}

/// The displayed picture size from the parameter sets in an access unit, if it carries an SPS.
pub fn picture_size(codec: VideoCodec, au: &[u8]) -> Option<(u32, u32)> {
    for nal in nals(au) {
        if nal.is_empty() { continue; }
        match codec {
            VideoCodec::H265 if nal_type(codec, nal[0]) == 33 => {
                let s = crate::hevc::parse_sps(nal).ok()?;
                return Some((s.display_width(), s.display_height()));
            }
            VideoCodec::H264 if nal_type(codec, nal[0]) == 7 => return h264_sps_size(nal),
            _ => {}
        }
    }
    None
}

fn h264_sps_size(nal: &[u8]) -> Option<(u32, u32)> {
    let d = rbsp(&nal[1..], 1024);
    let mut r = BitReader::new(&d);
    let profile = r.u(8);
    r.skip(16);
    r.ue();
    let mut chroma = 1;
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        chroma = r.ue();
        if chroma == 3 { r.skip(1); }
        r.ue();
        r.ue();
        r.skip(1);
        if r.u1() {
            for i in 0..if chroma != 3 { 8 } else { 12 } {
                if r.u1() {
                    let n = if i < 6 { 16 } else { 64 };
                    let (mut last, mut next) = (8i32, 8i32);
                    for _ in 0..n {
                        if next != 0 { next = (last + r.se() + 256) % 256; }
                        if next != 0 { last = next; }
                    }
                }
            }
        }
    }
    r.ue();
    let poc_type = r.ue();
    if poc_type == 0 {
        r.ue();
    } else if poc_type == 1 {
        r.skip(1);
        r.se();
        r.se();
        let n = r.ue();
        if n > 255 { return None; } // (a damaged SPS: the count is at most 255)
        for _ in 0..n { r.se(); }
    }
    r.ue();
    r.skip(1);
    let w_mbs = r.ue() + 1;
    let h_units = r.ue() + 1;
    let frame_mbs_only = r.u1();
    if !frame_mbs_only { r.skip(1); }
    r.skip(1);
    let mut w = w_mbs * 16;
    let mut h = h_units * 16 * if frame_mbs_only { 1 } else { 2 };
    if r.u1() {
        let (cl, cr, ct, cb) = (r.ue(), r.ue(), r.ue(), r.ue());
        let (sx, sy) = match chroma { 1 => (2, 2), 2 => (2, 1), _ => (1, 1) };
        let sy = sy * if frame_mbs_only { 1 } else { 2 };
        w = w.saturating_sub((cl + cr) * sx);
        h = h.saturating_sub((ct + cb) * sy);
    }
    if r.overrun { None } else { Some((w, h)) }
}

/// Split an ADTS stream into frames.
pub fn adts_frames(stream: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 7 <= stream.len() {
        if stream[i] != 0xFF || stream[i + 1] & 0xF0 != 0xF0 {
            i += 1;
            continue;
        }
        let len = (((stream[i + 3] & 3) as usize) << 11) | ((stream[i + 4] as usize) << 3) | ((stream[i + 5] as usize) >> 5);
        if len < 7 || i + len > stream.len() { break; }
        out.push(stream[i..i + len].to_vec());
        i += len;
    }
    out
}
