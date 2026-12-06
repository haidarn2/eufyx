//! Media framing shared by live, 24/7 playback and recording download (Kotlin `Media.kt`, SDK `p2p/video.js`,
//! `annexb.js`, `audio-frame.js`).
//!
//! Video frame (CMD 1300): a 22-byte header `[payloadLength u32][flags u8 (bit0 keyframe)][?][sequence u16]
//! [?2][width i16][height i16][timestamp: u32, or 6-byte epoch ms on HomeBase 3][?2]` then the body. On a HomeBase 3
//! live stream a keyframe carries a 129-byte ECIES envelope (our P-256 key) holding the 32-byte media key; every
//! frame body is AES-256-GCM (`tag @151`, `nonce @167`, ciphertext from 179, AAD "eufy security").
//! Audio frame (CMD 1301): a 16-byte header (`[len u32]`, codec id @5: 0 AAC-LC/ADTS, 2 G.711 A-law, 7 AAC-ELD),
//! sealed as `[tag 16 @16][nonce 12 @32][ciphertext @44]` with the same media key when the stream is encrypted.

use p256::SecretKey;

use crate::api::{AudioCodec, VideoCodec};
use crate::bytes::{i16le, u16le, u32le, ule_n};
use crate::crypto::{self, GcmKey, GCM_AAD};

pub(crate) mod video_header {
    use super::*;
    pub const LEN: usize = 22;
    pub fn payload_length(b: &[u8]) -> usize { u32le(b, 0) as usize }
    pub fn keyframe(b: &[u8]) -> bool { b[4] & 1 == 1 }
    pub fn sequence(b: &[u8]) -> u32 { u16le(b, 6) }
    pub fn width(b: &[u8]) -> i32 { i16le(b, 10) }
    pub fn height(b: &[u8]) -> i32 { i16le(b, 12) }
    pub fn timestamp32(b: &[u8]) -> u32 { u32le(b, 14) }
    /// The HomeBase 3's 6-byte stamp at offset 14: epoch milliseconds.
    pub fn stamp48(b: &[u8]) -> i64 { ule_n(b, 14, 6) }
}
use video_header as vh;

pub(crate) struct VideoFrameDecoder { ecc: SecretKey, pub media_key: Option<[u8; 32]>, gcm: Option<GcmKey> }

impl VideoFrameDecoder {
    pub fn new(ecc: SecretKey) -> Self { VideoFrameDecoder { ecc, media_key: None, gcm: None } }

    /// Decrypted Annex-B body of one frame, or None when it can't be opened (no key yet, bad tag).
    pub fn decode(&mut self, p: &[u8]) -> Option<Vec<u8>> {
        if p.len() < vh::LEN { return None; }
        if vh::keyframe(p) {
            if p.len() < 22 + 129 { return None; }
            let key = crypto::ecies_unwrap(&p[22..22 + 129], &self.ecc, true, true)?;
            if key.len() != 32 { return None; }
            let mut k = [0u8; 32];
            k.copy_from_slice(&key);
            if self.media_key != Some(k) { self.gcm = GcmKey::new(&k); self.media_key = Some(k); }
        }
        let g = self.gcm.as_ref()?;
        if p.len() < 179 { return None; }
        g.open(&p[167..179], GCM_AAD, &p[151..167], &p[179..])
    }

    pub fn open_audio(&self, frame: &[u8]) -> Option<Vec<u8>> {
        let g = self.gcm.as_ref()?;
        if !audio::is_sealed(frame) { return None; }
        let n = u32le(frame, 0) as usize;
        g.open(&frame[32..44], GCM_AAD, &frame[16..32], &frame[44..44 + n])
    }
}

pub(crate) mod audio {
    use super::*;
    pub const HEADER: usize = 16;
    pub fn codec_of(frame: &[u8]) -> Option<AudioCodec> {
        if frame.len() <= 5 { return None; }
        match frame[5] { 0 => Some(AudioCodec::AacLc), 2 => Some(AudioCodec::G711A), 7 => Some(AudioCodec::AacEld), _ => None }
    }
    pub fn is_sealed(frame: &[u8]) -> bool { frame.len() >= 44 && frame.len() as u64 >= 44 + u32le(frame, 0) as u64 }
}

/// One complete video access unit.
pub(crate) struct AccessUnit { pub keyframe: bool, pub width: i32, pub height: i32, pub timestamp32: u32, pub stamp48: i64, pub data: Vec<u8> }

/// Joins a unit the station split into fixed-size pieces (each piece's `payloadLength` equals the chunk size; the
/// last is shorter): 64,000 bytes on a HomeBase 2, 409,600 on a HomeBase 3; reports a unit whose tail never arrived.
pub(crate) struct AccessUnitAssembler { chunk_sizes: Vec<usize>, open_header: Option<[u8; vh::LEN]>, chunks: Vec<Vec<u8>>, carried: usize, pub dropped: u64 }

pub(crate) const HB2_CHUNK: usize = 64_000;
pub(crate) const HB3_CHUNK: usize = 409_600;

pub(crate) fn begins_access_unit(b: &[u8]) -> bool {
    b.len() >= 4 && b[0] == 0 && b[1] == 0 && (b[2] == 1 || (b[2] == 0 && b[3] == 1))
}

impl AccessUnitAssembler {
    pub fn new(chunk_sizes: &[usize]) -> Self { AccessUnitAssembler { chunk_sizes: chunk_sizes.to_vec(), open_header: None, chunks: Vec::new(), carried: 0, dropped: 0 } }

    /// `decode` turns the frame (header included) into its clear Annex-B body. Returns (unit, a partial unit was dropped).
    pub fn push(&mut self, frame: &[u8], decode: impl FnOnce(&[u8]) -> Option<Vec<u8>>) -> (Option<AccessUnit>, bool) {
        if frame.len() < vh::LEN { let d = self.discard(); return (None, d); }
        let body = match decode(frame) { Some(b) if !b.is_empty() => b, _ => { let d = self.discard(); return (None, d); } };
        let full = { let n = vh::payload_length(frame); self.chunk_sizes.contains(&n) };
        if let Some(open) = self.open_header {
            if same_unit(&open, frame) && !begins_access_unit(&body) {
                self.carried += body.len();
                self.chunks.push(body);
                if full { return (None, false); }
                let mut data = Vec::with_capacity(self.carried);
                for c in self.chunks.drain(..) { data.extend_from_slice(&c); }
                self.open_header = None;
                self.carried = 0;
                return (Some(unit_of(&open, data)), false);
            }
        }
        let dropped = self.discard();
        if !begins_access_unit(&body) { return (None, dropped); }
        if full {
            let mut h = [0u8; vh::LEN];
            h.copy_from_slice(&frame[..vh::LEN]);
            self.open_header = Some(h);
            self.carried = body.len();
            self.chunks.push(body);
            return (None, dropped);
        }
        (Some(unit_of(frame, body)), dropped)
    }

    /// Drop a partial unit; true when one was open.
    pub fn discard(&mut self) -> bool {
        if self.open_header.is_none() { return false; }
        self.open_header = None;
        self.chunks.clear();
        self.carried = 0;
        self.dropped += 1;
        true
    }
}

fn same_unit(open: &[u8], next: &[u8]) -> bool {
    vh::sequence(next) == vh::sequence(open) && vh::timestamp32(next).wrapping_sub(vh::timestamp32(open)) <= 100
}

fn unit_of(header: &[u8], data: Vec<u8>) -> AccessUnit {
    let key = vh::keyframe(header);
    let keyframe = key || annexb::sniff_codec(&data).map(|c| annexb::has_idr(&data, c)).unwrap_or(false);
    AccessUnit { keyframe, width: vh::width(header), height: vh::height(header), timestamp32: vh::timestamp32(header), stamp48: vh::stamp48(header), data }
}

/// A clear recorded frame's body (24/7 and downloads): the payload after the 22-byte header.
pub(crate) fn clear_body(p: &[u8]) -> Option<Vec<u8>> {
    let end = 22 + vh::payload_length(p);
    if p.len() >= end && end > 22 { Some(p[22..end].to_vec()) } else { None }
}

pub(crate) mod annexb {
    use super::*;

    /// Offsets of NAL payloads (just after each 00 00 01 / 00 00 00 01 start code).
    pub fn nal_starts(b: &[u8], limit: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let n = limit.min(b.len());
        let mut i = 0;
        while i + 3 < n {
            if b[i] == 0 && b[i + 1] == 0 {
                if b[i + 2] == 1 { out.push(i + 3); i += 3; continue; }
                if i + 4 < n && b[i + 2] == 0 && b[i + 3] == 1 { out.push(i + 4); i += 4; continue; }
            }
            i += 1;
        }
        out
    }

    pub fn sniff_codec(b: &[u8]) -> Option<VideoCodec> {
        for p in nal_starts(b, b.len().min(128)) {
            if p > 64 { break; }
            let x = b[p];
            let hevc = (x >> 1) & 63;
            if hevc == 32 || hevc == 33 || hevc == 34 { return Some(VideoCodec::H265); }
            let avc = x & 31;
            if avc == 7 || avc == 8 { return Some(VideoCodec::H264); }
        }
        None
    }

    pub fn has_idr(b: &[u8], codec: VideoCodec) -> bool {
        nal_starts(b, b.len()).into_iter().any(|p| {
            let x = b[p];
            if codec == VideoCodec::H265 { let t = (x >> 1) & 63; t == 19 || t == 20 } else { x & 31 == 5 }
        })
    }

    fn start_code_begin(b: &[u8], payload_off: usize) -> usize {
        let three = payload_off - 3;
        if three >= 1 && b[three - 1] == 0 { three - 1 } else { three }
    }

    #[derive(Clone)]
    pub struct ParamSets { #[allow(dead_code)] pub codec: VideoCodec, pub vps: Vec<Vec<u8>>, pub sps: Vec<Vec<u8>>, pub pps: Vec<Vec<u8>> }

    /// VPS/SPS/PPS NAL units (without start codes) found in a unit. Only the leading NALs are scanned.
    pub fn param_sets(b: &[u8]) -> Option<ParamSets> {
        let codec = sniff_codec(b)?;
        let starts = nal_starts(b, b.len().min(4096));
        let (mut vps, mut sps, mut pps) = (Vec::new(), Vec::new(), Vec::new());
        for k in 0..starts.len() {
            let s = starts[k];
            if k + 1 >= starts.len() { break; }
            let e = start_code_begin(b, starts[k + 1]);
            if e <= s { continue; }
            let x = b[s];
            if codec == VideoCodec::H265 {
                match (x >> 1) & 63 { 32 => vps.push(b[s..e].to_vec()), 33 => sps.push(b[s..e].to_vec()), 34 => pps.push(b[s..e].to_vec()), _ => {} }
            } else {
                match x & 31 { 7 => sps.push(b[s..e].to_vec()), 8 => pps.push(b[s..e].to_vec()), _ => {} }
            }
        }
        if sps.is_empty() && pps.is_empty() { return None; }
        Some(ParamSets { codec, vps, sps, pps })
    }

    /// Prefix parameter sets (with 4-byte start codes) to a unit.
    pub fn prefix(sets: &ParamSets, unit: &[u8]) -> Vec<u8> {
        let all: Vec<&Vec<u8>> = sets.vps.iter().chain(&sets.sps).chain(&sets.pps).collect();
        let mut out = Vec::with_capacity(unit.len() + all.iter().map(|x| x.len() + 4).sum::<usize>());
        for x in all { out.extend_from_slice(&[0, 0, 0, 1]); out.extend_from_slice(x); }
        out.extend_from_slice(unit);
        out
    }

    /// Displayed size from an SPS (H.264 or H.265), or None.
    pub fn geometry(codec: VideoCodec, sps: &[u8]) -> Option<(i32, i32)> {
        if codec == VideoCodec::H264 { h264_geometry(sps) } else { h265_geometry(sps) }
    }

    struct Rbsp { bytes: Vec<u8>, bit: usize }

    impl Rbsp {
        fn new(nal: &[u8], header_bytes: usize) -> Rbsp {
            let mut bytes = Vec::with_capacity(nal.len());
            let mut z = 0;
            for &x in nal.iter().skip(header_bytes) {
                if x == 3 && z >= 2 { z = 0; continue; }
                z = if x == 0 { z + 1 } else { 0 };
                bytes.push(x);
            }
            Rbsp { bytes, bit: 0 }
        }
        fn u(&mut self, n: u32) -> Option<u32> {
            let mut v = 0u32;
            for _ in 0..n {
                let idx = self.bit >> 3;
                let byte = *self.bytes.get(idx)?;
                v = (v << 1) | ((byte >> (7 - (self.bit & 7))) & 1) as u32;
                self.bit += 1;
            }
            Some(v)
        }
        fn skip(&mut self, n: u32) -> Option<()> { for _ in 0..n { self.u(1)?; } Some(()) }
        fn ue(&mut self) -> Option<u32> {
            let mut zeros = 0;
            while self.u(1)? == 0 { zeros += 1; if zeros > 31 { return None; } }
            if zeros == 0 { Some(0) } else { Some((1u32 << zeros) - 1 + self.u(zeros)?) }
        }
        fn se(&mut self) -> Option<i32> { let c = self.ue()? as i64; Some(if c % 2 == 0 { -(c / 2) as i32 } else { ((c + 1) / 2) as i32 }) }
        fn scaling_list(&mut self, n: usize) -> Option<()> {
            let mut next = 8i32;
            let mut i = 0;
            while i < n && next != 0 { next = (next + self.se()? + 256) % 256; i += 1; }
            Some(())
        }
    }

    const H264_CHROMA_PROFILES: [u32; 14] = [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135, 144];
    fn sub(chroma: u32) -> Option<(i32, i32)> { match chroma { 0 => Some((1, 1)), 1 => Some((2, 2)), 2 => Some((2, 1)), 3 => Some((1, 1)), _ => None } }

    fn h264_geometry(sps: &[u8]) -> Option<(i32, i32)> {
        let mut r = Rbsp::new(sps, 1);
        let profile = r.u(8)?; r.u(8)?; r.u(8)?; r.ue()?;
        let mut chroma = 1;
        let mut separate = false;
        if H264_CHROMA_PROFILES.contains(&profile) {
            chroma = r.ue()?;
            if chroma == 3 { separate = r.u(1)? == 1; }
            r.ue()?; r.ue()?; r.u(1)?;
            if r.u(1)? == 1 {
                for i in 0..(if chroma != 3 { 8 } else { 12 }) { if r.u(1)? == 1 { r.scaling_list(if i < 6 { 16 } else { 64 })?; } }
            }
        }
        r.ue()?;
        let poc_type = r.ue()?;
        if poc_type == 0 { r.ue()?; } else if poc_type == 1 { r.u(1)?; r.se()?; r.se()?; let c = r.ue()?; for _ in 0..c { r.se()?; } }
        r.ue()?; r.u(1)?;
        let w_mbs = r.ue()? as i32 + 1;
        let h_map = r.ue()? as i32 + 1;
        let frame_mbs_only = r.u(1)? == 1;
        if !frame_mbs_only { r.u(1)?; }
        r.u(1)?;
        let (mut cl, mut cr, mut ct, mut cb) = (0, 0, 0, 0);
        if r.u(1)? == 1 { cl = r.ue()? as i32; cr = r.ue()? as i32; ct = r.ue()? as i32; cb = r.ue()? as i32; }
        let (sw, sh) = sub(if separate { 0 } else { chroma })?;
        let ff = if frame_mbs_only { 1 } else { 2 };
        Some((w_mbs * 16 - sw * (cl + cr), ff * h_map * 16 - sh * ff * (ct + cb)))
    }

    fn h265_geometry(sps: &[u8]) -> Option<(i32, i32)> {
        let mut r = Rbsp::new(sps, 2);
        r.u(4)?;
        let max_sub = r.u(3)? as usize;
        r.u(1)?;
        r.skip(32)?; r.skip(32)?; r.skip(24)?; r.u(8)?;
        let mut pp = vec![false; max_sub];
        let mut lp = vec![false; max_sub];
        for i in 0..max_sub { pp[i] = r.u(1)? == 1; lp[i] = r.u(1)? == 1; }
        if max_sub > 0 { for _ in max_sub..8 { r.u(2)?; } }
        for i in 0..max_sub {
            if pp[i] { r.skip(32)?; r.skip(32)?; r.skip(24)?; }
            if lp[i] { r.u(8)?; }
        }
        r.ue()?;
        let chroma = r.ue()?;
        if chroma == 3 { r.u(1)?; }
        let w = r.ue()? as i32;
        let h = r.ue()? as i32;
        let (mut cl, mut cr, mut ct, mut cb) = (0, 0, 0, 0);
        if r.u(1)? == 1 { cl = r.ue()? as i32; cr = r.ue()? as i32; ct = r.ue()? as i32; cb = r.ue()? as i32; }
        let (sw, sh) = sub(chroma)?;
        Some((w - sw * (cl + cr), h - sh * (ct + cb)))
    }
}

/// Keeps a stream's parameter sets so every keyframe handed out carries them (shared by live, 24/7 and downloads).
#[derive(Default)]
pub(crate) struct ParamKeeper { pub params: Option<annexb::ParamSets>, pub codec: Option<VideoCodec> }

impl ParamKeeper {
    /// For a keyframe: note its codec / parameter sets, or prefix the last ones when it has none.
    pub fn keyframe(&mut self, data: Vec<u8>) -> Vec<u8> {
        if let Some(c) = annexb::sniff_codec(&data) { self.codec = Some(c); }
        match annexb::param_sets(&data) {
            Some(p) => { self.params = Some(p); data }
            None => match &self.params { Some(p) => annexb::prefix(p, &data), None => data },
        }
    }
    pub fn codec(&self) -> VideoCodec { self.codec.unwrap_or(VideoCodec::H264) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annexb_basics() {
        // H.265 VPS/SPS/PPS + IDR.
        let unit = [0u8, 0, 0, 1, 0x40, 1, 9, 0, 0, 0, 1, 0x42, 1, 8, 0, 0, 1, 0x44, 1, 7, 0, 0, 0, 1, 0x26, 1, 5];
        assert_eq!(annexb::sniff_codec(&unit), Some(VideoCodec::H265));
        assert!(annexb::has_idr(&unit, VideoCodec::H265));
        let p = annexb::param_sets(&unit).unwrap();
        assert_eq!((p.vps.len(), p.sps.len(), p.pps.len()), (1, 1, 1));
        let bare = [0u8, 0, 0, 1, 0x26, 1, 5];
        let pre = annexb::prefix(&p, &bare);
        assert!(pre.len() > bare.len() && pre.ends_with(&bare));
    }

    #[test]
    fn h264_sps_geometry() {
        // A 1280x720 baseline SPS.
        let sps = crate::bytes::unhex("6742c01fda014016ec04400000030040000007a3c60ca8");
        assert_eq!(annexb::geometry(VideoCodec::H264, &sps), Some((1280, 720)));
    }

    #[test]
    fn assembler_joins_pieces() {
        let mut a = AccessUnitAssembler::new(&[8]);
        let hdr = |len: u32| { let mut h = vec![0u8; 22]; h[0..4].copy_from_slice(&len.to_le_bytes()); h[4] = 1; h };
        let mut f1 = hdr(8); f1.extend_from_slice(&[0, 0, 0, 1, 0x65, 1, 2, 3]);
        let mut f2 = hdr(3); f2.extend_from_slice(&[4, 5, 6]);
        let (u, _) = a.push(&f1, clear_body);
        assert!(u.is_none());
        let (u, _) = a.push(&f2, clear_body);
        let u = u.unwrap();
        assert_eq!(u.data.len(), 11);
        assert!(u.keyframe);
    }
}
