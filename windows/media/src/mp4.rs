//! A small MP4 writer for what a camera stream already carries: H.264 / H.265 access units (Annex-B) and AAC
//! (ADTS AAC-LC, or eufy's raw AAC-ELD), stored as they are (no re-encoding).
//!
//! The file is a plain ISO-BMFF MP4: `ftyp`, one `mdat` the samples are appended to as they come (so memory holds only
//! the sample tables), and the `moov` written at the end by [`Mp4Writer::finish`]. A file whose writer never finished
//! (the app was killed) has no `moov` and won't play; recordings are short and finish on every normal stop.
//!
//! Video: starts at the first keyframe that carries its parameter sets; the first ones go into the sample entry
//! (`avc1`/`avcC`, `hev1`/`hvcC`) and every keyframe keeps its own in the sample too (in-band, which `hev1` allows),
//! so a stream that changes picture size mid-way plays on: the S4's own event recordings switch from 2688×3040 to
//! 1280×1440 a few seconds in. Samples are stored length-prefixed; times come from the stream's millisecond stamps
//! (timescale 90 kHz). A different codec mid-stream ends the file ([`PushError::Changed`]).
//!
//! Sound: AAC-LC from ADTS (the header is dropped, the AudioSpecificConfig is derived from it) at 1024 samples per
//! frame, or AAC-ELD (ASC F8 F0 30 00: 16 kHz mono, 480 samples per frame). G.711 isn't stored (MP4 players rarely
//! take it). Sound before the first picture is dropped; the track's start is placed with an edit list.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use eufy_core::api::{AudioCodec, VideoCodec};

use crate::bits::{nals, rbsp};

const VIDEO_TIMESCALE: u32 = 90_000;
const MOVIE_TIMESCALE: u32 = 1000;
/// eufy's AAC-ELD AudioSpecificConfig: AOT 39, 16 kHz, mono, 480-sample frames.
pub const ELD_ASC: [u8; 4] = [0xF8, 0xF0, 0x30, 0x00];
const ADTS_RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

#[derive(Debug)]
pub enum PushError {
    /// The stream changed codec: finish this file (and start another).
    Changed,
    Io(io::Error),
}

impl From<io::Error> for PushError {
    fn from(e: io::Error) -> Self { PushError::Io(e) }
}

impl std::fmt::Display for PushError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PushError::Changed => f.write_str("the stream changed format"),
            PushError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// What a finished file holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mp4Summary {
    pub video_frames: u32,
    pub audio_frames: u32,
    pub duration_ms: i64,
    pub bytes: u64,
}

#[derive(Default)]
struct Track {
    sizes: Vec<u32>,
    offsets: Vec<u64>,
    /// Decode times in the track's timescale, from the track's first sample.
    times: Vec<u64>,
    /// 1-based numbers of the sync samples (video).
    sync: Vec<u32>,
    /// The track's first sample on the movie clock (ms from the movie's start).
    start_ms: i64,
}

struct Video {
    codec: VideoCodec,
    width: u32,
    height: u32,
    /// H.265: VPS, SPS, PPS; H.264: SPS, PPS.
    vps: Vec<Vec<u8>>,
    sps: Vec<Vec<u8>>,
    pps: Vec<Vec<u8>>,
    track: Track,
    first_ts: i64,
    last_ts: i64,
    /// Added to the stream's stamps: what a restarted stream's clock is behind (or ahead of) the file's.
    shift: i64,
}

struct Audio {
    asc: Vec<u8>,
    rate: u32,
    channels: u16,
    frame_len: u32,
    track: Track,
    next_time: u64,
}

pub struct Mp4Writer {
    out: BufWriter<File>,
    mdat_at: u64,
    pos: u64,
    video: Option<Video>,
    audio: Option<Audio>,
    audio_off: bool,
}

fn nal_type(codec: VideoCodec, nal: &[u8]) -> u8 {
    match codec { VideoCodec::H264 => nal[0] & 0x1f, VideoCodec::H265 => (nal[0] >> 1) & 0x3f }
}

impl Mp4Writer {
    /// Create (or overwrite) `path`. `audio`: store sound (when it's a kind MP4 carries).
    pub fn create(path: &Path, audio: bool) -> io::Result<Mp4Writer> {
        let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);
        let mut ftyp = Vec::new();
        bx(&mut ftyp, b"ftyp", |b| {
            b.extend_from_slice(b"isom");
            b.extend_from_slice(&512u32.to_be_bytes());
            for brand in [b"isom", b"iso2", b"avc1", b"mp41"] { b.extend_from_slice(brand); }
        });
        out.write_all(&ftyp)?;
        let mdat_at = ftyp.len() as u64;
        // A 64-bit mdat header (size patched at the end).
        out.write_all(&1u32.to_be_bytes())?;
        out.write_all(b"mdat")?;
        out.write_all(&0u64.to_be_bytes())?;
        Ok(Mp4Writer { out, mdat_at, pos: mdat_at + 16, video: None, audio: None, audio_off: !audio })
    }

    /// The picture has started (a keyframe with its parameter sets has been stored).
    pub fn started(&self) -> bool { self.video.is_some() }

    /// Milliseconds of picture stored so far.
    pub fn duration_ms(&self) -> i64 { self.video.as_ref().map(|v| v.last_ts - v.first_ts).unwrap_or(0) }

    /// Bytes written so far.
    pub fn bytes(&self) -> u64 { self.pos }

    /// One access unit (Annex-B), with the stream's timestamp (ms).
    pub fn push_video(&mut self, codec: VideoCodec, keyframe: bool, ts_ms: i64, au: &[u8]) -> Result<(), PushError> {
        let units = nals(au);
        let (mut vps, mut sps, mut pps) = (Vec::new(), Vec::new(), Vec::new());
        let mut body = Vec::with_capacity(au.len() + 16);
        let mut pictures = false;
        for n in &units {
            if n.is_empty() { continue; }
            match (codec, nal_type(codec, n)) {
                (VideoCodec::H265, 32) => vps.push(n.to_vec()),
                (VideoCodec::H265, 33) | (VideoCodec::H264, 7) => sps.push(n.to_vec()),
                (VideoCodec::H265, 34) | (VideoCodec::H264, 8) => pps.push(n.to_vec()),
                (VideoCodec::H265, 35) | (VideoCodec::H264, 9) => continue, // access unit delimiters
                _ => pictures = true,
            }
            body.extend_from_slice(&(n.len() as u32).to_be_bytes());
            body.extend_from_slice(n);
        }
        match &self.video {
            None => {
                let ok = keyframe && !sps.is_empty() && !pps.is_empty() && (codec == VideoCodec::H264 || !vps.is_empty());
                if !ok || !pictures { return Ok(()); }
                let (width, height) = crate::annexb::picture_size(codec, au).unwrap_or((0, 0));
                self.video = Some(Video { codec, width, height, vps, sps, pps, track: Track::default(), first_ts: ts_ms, last_ts: ts_ms, shift: 0 });
            }
            Some(v) => {
                if v.codec != codec { return Err(PushError::Changed); }
                if !pictures { return Ok(()); }
            }
        }
        let offset = self.pos;
        self.out.write_all(&body)?;
        self.pos += body.len() as u64;
        let v = self.video.as_mut().unwrap();
        // Stamps only go forward: a stream that restarted its clock (or jumped) carries on from where the file had
        // got to, at its own pace from there on.
        let mut ts = ts_ms + v.shift;
        if !v.track.sizes.is_empty() && (ts <= v.last_ts || ts > v.last_ts + 5000) {
            v.shift += v.last_ts + 33 - ts;
            ts = v.last_ts + 33;
        }
        v.last_ts = ts;
        let t = &mut v.track;
        t.sizes.push(body.len() as u32);
        t.offsets.push(offset);
        t.times.push(((ts - v.first_ts).max(0) as u64) * (VIDEO_TIMESCALE as u64 / 1000));
        if keyframe { t.sync.push(t.sizes.len() as u32); }
        Ok(())
    }

    /// One sound frame: ADTS (AAC-LC, header included) or a raw AAC-ELD unit. Before the first picture: dropped.
    pub fn push_audio(&mut self, codec: AudioCodec, ts_ms: i64, data: &[u8]) -> io::Result<()> {
        if self.audio_off { return Ok(()); }
        let Some(v) = &self.video else { return Ok(()) };
        let ts_ms = ts_ms + v.shift;
        if ts_ms < v.first_ts { return Ok(()); }
        let start_ms = ts_ms - v.first_ts;
        let payload: &[u8] = match codec {
            AudioCodec::AacLc => {
                if data.len() < 7 || data[0] != 0xFF || data[1] & 0xF0 != 0xF0 { return Ok(()); }
                let hl = if data[1] & 1 == 0 { 9 } else { 7 };
                if self.audio.is_none() {
                    let aot = ((data[2] >> 6) & 3) + 1;
                    let fi = (data[2] >> 2) & 0xF;
                    let ch = ((data[2] & 1) << 2) | (data[3] >> 6);
                    let Some(&rate) = ADTS_RATES.get(fi as usize) else { return Ok(()) };
                    let asc = vec![(aot << 3) | (fi >> 1), ((fi & 1) << 7) | (ch << 3)];
                    self.audio = Some(Audio { asc, rate, channels: ch.max(1) as u16, frame_len: 1024, track: Track { start_ms, ..Default::default() }, next_time: 0 });
                }
                if data.len() <= hl { return Ok(()); }
                &data[hl..]
            }
            AudioCodec::AacEld => {
                if self.audio.is_none() {
                    self.audio = Some(Audio { asc: ELD_ASC.to_vec(), rate: 16000, channels: 1, frame_len: 480, track: Track { start_ms, ..Default::default() }, next_time: 0 });
                }
                data
            }
            AudioCodec::G711A => {
                self.audio_off = true;
                return Ok(());
            }
        };
        if payload.is_empty() { return Ok(()); }
        let offset = self.pos;
        self.out.write_all(payload)?;
        self.pos += payload.len() as u64;
        let a = self.audio.as_mut().unwrap();
        a.track.sizes.push(payload.len() as u32);
        a.track.offsets.push(offset);
        a.track.times.push(a.next_time);
        a.next_time += a.frame_len as u64;
        Ok(())
    }

    /// Write the index and close the file. A file without a picture is still closed (and has no tracks).
    pub fn finish(mut self) -> io::Result<Mp4Summary> {
        let movie_ms = self.video.as_ref().map(|v| v.last_ts - v.first_ts + frame_ms(&v.track)).unwrap_or(0).max(0);
        let mut moov = Vec::new();
        bx(&mut moov, b"moov", |b| {
            full(b, b"mvhd", 0, 0, |b| {
                b.extend_from_slice(&[0; 8]); // creation, modification
                b.extend_from_slice(&MOVIE_TIMESCALE.to_be_bytes());
                b.extend_from_slice(&(movie_ms as u32).to_be_bytes());
                b.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
                b.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
                b.extend_from_slice(&[0; 10]);
                matrix(b);
                b.extend_from_slice(&[0; 24]);
                b.extend_from_slice(&3u32.to_be_bytes()); // next track id
            });
            if let Some(v) = &self.video {
                trak_video(b, v);
            }
            if let Some(a) = &self.audio {
                if !a.track.sizes.is_empty() { trak_audio(b, a); }
            }
        });
        self.out.write_all(&moov)?;
        let end = self.pos + moov.len() as u64;
        let mdat_size = self.pos - self.mdat_at;
        self.out.flush()?;
        let mut f = self.out.into_inner().map_err(|e| e.into_error())?;
        f.seek(SeekFrom::Start(self.mdat_at + 8))?;
        f.write_all(&mdat_size.to_be_bytes())?;
        f.sync_all()?;
        Ok(Mp4Summary {
            video_frames: self.video.as_ref().map(|v| v.track.sizes.len() as u32).unwrap_or(0),
            audio_frames: self.audio.as_ref().map(|a| a.track.sizes.len() as u32).unwrap_or(0),
            duration_ms: movie_ms,
            bytes: end,
        })
    }
}

/// A video track's typical frame length (ms): the last step between frames, else 33.
fn frame_ms(t: &Track) -> i64 {
    let n = t.times.len();
    if n >= 2 { ((t.times[n - 1] - t.times[n - 2]) / (VIDEO_TIMESCALE as u64 / 1000)).clamp(1, 1000) as i64 } else { 33 }
}

fn bx(out: &mut Vec<u8>, kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(kind);
    body(out);
    let size = (out.len() - at) as u32;
    out[at..at + 4].copy_from_slice(&size.to_be_bytes());
}

fn full(out: &mut Vec<u8>, kind: &[u8; 4], version: u8, flags: u32, body: impl FnOnce(&mut Vec<u8>)) {
    bx(out, kind, |b| {
        b.push(version);
        b.extend_from_slice(&flags.to_be_bytes()[1..]);
        body(b);
    })
}

fn matrix(b: &mut Vec<u8>) {
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] { b.extend_from_slice(&v.to_be_bytes()); }
}

/// tkhd, edts (the track's start on the movie clock), and the mdia shell around `stbl`.
#[allow(clippy::too_many_arguments)]
fn trak(b: &mut Vec<u8>, id: u32, handler: &[u8; 4], timescale: u32, media_dur: u64, start_ms: i64, size: Option<(u32, u32)>, stbl: impl FnOnce(&mut Vec<u8>)) {
    let dur_ms = media_dur * MOVIE_TIMESCALE as u64 / timescale as u64;
    bx(b, b"trak", |b| {
        full(b, b"tkhd", 0, 3, |b| {
            b.extend_from_slice(&[0; 8]);
            b.extend_from_slice(&id.to_be_bytes());
            b.extend_from_slice(&[0; 4]);
            b.extend_from_slice(&((dur_ms as i64 + start_ms.max(0)) as u32).to_be_bytes());
            b.extend_from_slice(&[0; 8]);
            b.extend_from_slice(&0u16.to_be_bytes()); // layer
            b.extend_from_slice(&0u16.to_be_bytes()); // alternate group
            b.extend_from_slice(&(if size.is_none() { 0x0100u16 } else { 0 }).to_be_bytes());
            b.extend_from_slice(&[0; 2]);
            matrix(b);
            let (w, h) = size.unwrap_or((0, 0));
            b.extend_from_slice(&(w << 16).to_be_bytes());
            b.extend_from_slice(&(h << 16).to_be_bytes());
        });
        if start_ms > 0 {
            bx(b, b"edts", |b| {
                full(b, b"elst", 0, 0, |b| {
                    b.extend_from_slice(&2u32.to_be_bytes());
                    // An empty edit for the time before the track's first sample, then the media.
                    b.extend_from_slice(&(start_ms as u32).to_be_bytes());
                    b.extend_from_slice(&(-1i32).to_be_bytes());
                    b.extend_from_slice(&0x0001_0000u32.to_be_bytes());
                    b.extend_from_slice(&(dur_ms as u32).to_be_bytes());
                    b.extend_from_slice(&0u32.to_be_bytes());
                    b.extend_from_slice(&0x0001_0000u32.to_be_bytes());
                });
            });
        }
        bx(b, b"mdia", |b| {
            full(b, b"mdhd", 0, 0, |b| {
                b.extend_from_slice(&[0; 8]);
                b.extend_from_slice(&timescale.to_be_bytes());
                b.extend_from_slice(&(media_dur as u32).to_be_bytes());
                b.extend_from_slice(&0x55C4u16.to_be_bytes()); // "und"
                b.extend_from_slice(&[0; 2]);
            });
            full(b, b"hdlr", 0, 0, |b| {
                b.extend_from_slice(&[0; 4]);
                b.extend_from_slice(handler);
                b.extend_from_slice(&[0; 12]);
                b.extend_from_slice(if size.is_some() { b"VideoHandler\0" } else { b"SoundHandler\0" });
            });
            bx(b, b"minf", |b| {
                if size.is_some() {
                    full(b, b"vmhd", 0, 1, |b| b.extend_from_slice(&[0; 8]));
                } else {
                    full(b, b"smhd", 0, 0, |b| b.extend_from_slice(&[0; 4]));
                }
                bx(b, b"dinf", |b| {
                    full(b, b"dref", 0, 0, |b| {
                        b.extend_from_slice(&1u32.to_be_bytes());
                        full(b, b"url ", 0, 1, |_| {});
                    });
                });
                bx(b, b"stbl", stbl);
            });
        });
    });
}

/// stts (from the decode times; the last sample lasts `last_dur`), stsc, stsz, co64, and stss when given.
fn tables(b: &mut Vec<u8>, t: &Track, last_dur: u32, sync: bool) {
    let n = t.times.len();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for i in 0..n {
        let d = if i + 1 < n { (t.times[i + 1].saturating_sub(t.times[i])).max(1) as u32 } else { last_dur };
        match runs.last_mut() { Some((c, dd)) if *dd == d => *c += 1, _ => runs.push((1, d)) }
    }
    full(b, b"stts", 0, 0, |b| {
        b.extend_from_slice(&(runs.len() as u32).to_be_bytes());
        for (c, d) in &runs {
            b.extend_from_slice(&c.to_be_bytes());
            b.extend_from_slice(&d.to_be_bytes());
        }
    });
    if sync {
        full(b, b"stss", 0, 0, |b| {
            b.extend_from_slice(&(t.sync.len() as u32).to_be_bytes());
            for s in &t.sync { b.extend_from_slice(&s.to_be_bytes()); }
        });
    }
    // One sample per chunk.
    full(b, b"stsc", 0, 0, |b| {
        b.extend_from_slice(&1u32.to_be_bytes());
        for v in [1u32, 1, 1] { b.extend_from_slice(&v.to_be_bytes()); }
    });
    full(b, b"stsz", 0, 0, |b| {
        b.extend_from_slice(&0u32.to_be_bytes());
        b.extend_from_slice(&(n as u32).to_be_bytes());
        for s in &t.sizes { b.extend_from_slice(&s.to_be_bytes()); }
    });
    full(b, b"co64", 0, 0, |b| {
        b.extend_from_slice(&(n as u32).to_be_bytes());
        for o in &t.offsets { b.extend_from_slice(&o.to_be_bytes()); }
    });
}

fn media_duration(t: &Track, last_dur: u32) -> u64 { t.times.last().map(|x| x + last_dur as u64).unwrap_or(0) }

fn trak_video(b: &mut Vec<u8>, v: &Video) {
    let last = (frame_ms(&v.track) as u32) * (VIDEO_TIMESCALE / 1000);
    let dur = media_duration(&v.track, last);
    trak(b, 1, b"vide", VIDEO_TIMESCALE, dur, 0, Some((v.width, v.height)), |b| {
        full(b, b"stsd", 0, 0, |b| {
            b.extend_from_slice(&1u32.to_be_bytes());
            let kind = if v.codec == VideoCodec::H264 { b"avc1" } else { b"hev1" };
            bx(b, kind, |b| {
                b.extend_from_slice(&[0; 6]);
                b.extend_from_slice(&1u16.to_be_bytes()); // data reference index
                b.extend_from_slice(&[0; 16]);
                b.extend_from_slice(&(v.width as u16).to_be_bytes());
                b.extend_from_slice(&(v.height as u16).to_be_bytes());
                b.extend_from_slice(&0x0048_0000u32.to_be_bytes());
                b.extend_from_slice(&0x0048_0000u32.to_be_bytes());
                b.extend_from_slice(&[0; 4]);
                b.extend_from_slice(&1u16.to_be_bytes()); // frame count
                b.extend_from_slice(&[0; 32]); // compressor name
                b.extend_from_slice(&0x0018u16.to_be_bytes());
                b.extend_from_slice(&(-1i16).to_be_bytes());
                if v.codec == VideoCodec::H264 { avcc(b, v) } else { hvcc(b, v) }
            });
        });
        tables(b, &v.track, last, true);
    });
}

fn avcc(b: &mut Vec<u8>, v: &Video) {
    let sps = &v.sps[0];
    bx(b, b"avcC", |b| {
        b.push(1);
        b.push(*sps.get(1).unwrap_or(&66));
        b.push(*sps.get(2).unwrap_or(&0));
        b.push(*sps.get(3).unwrap_or(&30));
        b.push(0xFF); // 4-byte lengths
        b.push(0xE0 | v.sps.len().min(31) as u8);
        for s in v.sps.iter().take(31) {
            b.extend_from_slice(&(s.len() as u16).to_be_bytes());
            b.extend_from_slice(s);
        }
        b.push(v.pps.len().min(255) as u8);
        for p in v.pps.iter().take(255) {
            b.extend_from_slice(&(p.len() as u16).to_be_bytes());
            b.extend_from_slice(p);
        }
    });
}

/// The HEVCDecoderConfigurationRecord: the SPS's general profile/tier/level copied as is, chroma and bit depths from
/// the parsed SPS.
fn hvcc(b: &mut Vec<u8>, v: &Video) {
    let sps = &v.sps[0];
    let r = rbsp(&sps[2.min(sps.len())..], 64);
    let mut ptl = [0u8; 12];
    if r.len() >= 13 { ptl.copy_from_slice(&r[1..13]); } else { ptl[0] = 1; ptl[11] = 93; }
    let sub_layers = r.first().map(|x| (x >> 1) & 7).unwrap_or(0) + 1;
    let nested = r.first().map(|x| x & 1).unwrap_or(1);
    let (chroma, bd_l, bd_c) = crate::hevc::parse_sps(sps).map(|s| (s.chroma_format_idc, s.bit_depth_luma, s.bit_depth_chroma)).unwrap_or((1, 8, 8));
    bx(b, b"hvcC", |b| {
        b.push(1);
        b.extend_from_slice(&ptl);
        b.extend_from_slice(&0xF000u16.to_be_bytes());
        b.push(0xFC);
        b.push(0xFC | (chroma as u8 & 3));
        b.push(0xF8 | (bd_l.saturating_sub(8) as u8 & 7));
        b.push(0xF8 | (bd_c.saturating_sub(8) as u8 & 7));
        b.extend_from_slice(&0u16.to_be_bytes());
        b.push((sub_layers << 3) | (nested << 2) | 3);
        b.push(3);
        for (ty, list) in [(32u8, &v.vps), (33, &v.sps), (34, &v.pps)] {
            b.push(0x80 | ty);
            b.extend_from_slice(&(list.len() as u16).to_be_bytes());
            for n in list.iter() {
                b.extend_from_slice(&(n.len() as u16).to_be_bytes());
                b.extend_from_slice(n);
            }
        }
    });
}

fn descriptor(b: &mut Vec<u8>, tag: u8, body: &[u8]) {
    b.push(tag);
    // Always the 4-byte length form (what most muxers write).
    let n = body.len() as u32;
    b.extend_from_slice(&[0x80 | ((n >> 21) & 0x7F) as u8, 0x80 | ((n >> 14) & 0x7F) as u8, 0x80 | ((n >> 7) & 0x7F) as u8, (n & 0x7F) as u8]);
    b.extend_from_slice(body);
}

fn trak_audio(b: &mut Vec<u8>, a: &Audio) {
    let dur = media_duration(&a.track, a.frame_len);
    trak(b, 2, b"soun", a.rate, dur, a.track.start_ms, None, |b| {
        full(b, b"stsd", 0, 0, |b| {
            b.extend_from_slice(&1u32.to_be_bytes());
            bx(b, b"mp4a", |b| {
                b.extend_from_slice(&[0; 6]);
                b.extend_from_slice(&1u16.to_be_bytes());
                b.extend_from_slice(&[0; 8]);
                b.extend_from_slice(&a.channels.to_be_bytes());
                b.extend_from_slice(&16u16.to_be_bytes());
                b.extend_from_slice(&[0; 4]);
                b.extend_from_slice(&((a.rate.min(65535)) << 16).to_be_bytes());
                full(b, b"esds", 0, 0, |b| {
                    let mut dsi = Vec::new();
                    descriptor(&mut dsi, 5, &a.asc);
                    let mut dcd = vec![0x40, 0x15, 0, 0x18, 0]; // MPEG-4 audio, audio stream, buffer size 6144
                    dcd.extend_from_slice(&128_000u32.to_be_bytes());
                    dcd.extend_from_slice(&64_000u32.to_be_bytes());
                    dcd.extend_from_slice(&dsi);
                    let mut es = vec![0, 0, 0]; // ES id 0, no flags
                    descriptor(&mut es, 4, &dcd);
                    descriptor(&mut es, 6, &[2]);
                    descriptor(b, 3, &es);
                });
            });
        });
        tables(b, &a.track, a.frame_len, false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boxes of a buffer: (type, offset, size).
    fn boxes(d: &[u8], from: usize, to: usize) -> Vec<(String, usize, usize)> {
        let mut out = Vec::new();
        let mut i = from;
        while i + 8 <= to {
            let mut size = u32::from_be_bytes(d[i..i + 4].try_into().unwrap()) as usize;
            let kind = String::from_utf8_lossy(&d[i + 4..i + 8]).to_string();
            if size == 1 { size = u64::from_be_bytes(d[i + 8..i + 16].try_into().unwrap()) as usize; }
            assert!(size >= 8 && i + size <= to, "bad box {kind} at {i}");
            out.push((kind, i, size));
            i += size;
        }
        assert_eq!(i, to);
        out
    }

    fn find<'a>(d: &'a [u8], path: &[&str]) -> Option<&'a [u8]> {
        let mut range = (0, d.len());
        for (k, name) in path.iter().enumerate() {
            let skip = match path.get(k.wrapping_sub(1)).copied() { Some("stsd") => 8, Some("avc1") | Some("hev1") => 78, Some("mp4a") => 28, Some("dref") => 8, _ => 0 };
            let (s, e) = range;
            let bs = boxes(d, s + skip, e);
            let (_, at, size) = bs.into_iter().find(|b| b.0 == *name)?;
            let hdr = if &d[at..at + 4] == [0, 0, 0, 1] { 16 } else { 8 };
            range = (at + hdr, at + size);
        }
        Some(&d[range.0..range.1])
    }

    // H.264 baseline SPS for 320×240, PPS, an IDR slice and a P slice (payloads are placeholders).
    const SPS: [u8; 8] = [0x67, 0x42, 0xC0, 0x1E, 0xF4, 0x0A, 0x0F, 0xC8];
    const PPS: [u8; 4] = [0x68, 0xCE, 0x3C, 0x80];

    fn au(nals: &[&[u8]]) -> Vec<u8> {
        let mut v = Vec::new();
        for n in nals {
            v.extend_from_slice(&[0, 0, 0, 1]);
            v.extend_from_slice(n);
        }
        v
    }

    #[test]
    fn h264_with_aac() {
        let dir = std::env::temp_dir().join(format!("eufyx-mp4-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.mp4");
        let mut w = Mp4Writer::create(&path, true).unwrap();
        // Sound and a P frame before the first keyframe: dropped.
        w.push_audio(AudioCodec::AacLc, 900, &[0xFF, 0xF1, 0x50, 0x80, 0x02, 0x1F, 0xFC, 1, 2, 3]).unwrap();
        w.push_video(VideoCodec::H264, false, 950, &au(&[&[0x41, 9, 9]])).unwrap();
        assert!(!w.started());
        w.push_video(VideoCodec::H264, true, 1000, &au(&[&[0x09, 0xF0], &SPS, &PPS, &[0x65, 1, 2, 3]])).unwrap();
        for i in 1..30 {
            w.push_video(VideoCodec::H264, false, 1000 + i * 40, &au(&[&[0x41, i as u8, 7]])).unwrap();
        }
        for i in 0..10 {
            w.push_audio(AudioCodec::AacLc, 1100 + i * 64, &[0xFF, 0xF1, 0x50, 0x80, 0x02, 0x1F, 0xFC, 1, 2, 3]).unwrap();
        }
        assert_eq!(w.duration_ms(), 29 * 40);
        let s = w.finish().unwrap();
        assert_eq!((s.video_frames, s.audio_frames), (30, 10));
        assert_eq!(s.duration_ms, 30 * 40);
        let d = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(s.bytes as usize, d.len());
        let top: Vec<String> = boxes(&d, 0, d.len()).into_iter().map(|b| b.0).collect();
        assert_eq!(top, ["ftyp", "mdat", "moov"]);
        let avcc = find(&d, &["moov", "trak", "mdia", "minf", "stbl", "stsd", "avc1", "avcC"]).unwrap();
        assert_eq!(&avcc[..6], &[1, 0x42, 0xC0, 0x1E, 0xFF, 0xE1]);
        assert_eq!(&avcc[6..8], &(SPS.len() as u16).to_be_bytes());
        let stss = find(&d, &["moov", "trak", "mdia", "minf", "stbl", "stss"]).unwrap();
        assert_eq!(stss, &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1]);
        let stts = find(&d, &["moov", "trak", "mdia", "minf", "stbl", "stts"]).unwrap();
        assert_eq!(&stts[4..16], &[0, 0, 0, 1, 0, 0, 0, 30, 0, 0, 0x0E, 0x10]); // 30 × 3600 (40 ms at 90 kHz)
        // The first sample: the parameter sets (in-band too) and the IDR slice, length-prefixed, without the AUD.
        let co64 = find(&d, &["moov", "trak", "mdia", "minf", "stbl", "co64"]).unwrap();
        let off = u64::from_be_bytes(co64[8..16].try_into().unwrap()) as usize;
        let n = SPS.len() + PPS.len() + 8;
        assert_eq!(&d[off..off + 5], &[0, 0, 0, SPS.len() as u8, 0x67]);
        assert_eq!(&d[off + n..off + n + 8], &[0, 0, 0, 4, 0x65, 1, 2, 3]);
        // The sound track: AAC-LC 44.1 kHz stereo → ASC 12 10; starts 100 ms in (edit list).
        let traks: Vec<_> = boxes(&d, 0, d.len()).into_iter().filter(|b| b.0 == "moov").collect();
        let moov = &d[traks[0].1 + 8..traks[0].1 + traks[0].2];
        let tr: Vec<_> = boxes(moov, 0, moov.len()).into_iter().filter(|b| b.0 == "trak").collect();
        assert_eq!(tr.len(), 2);
        let audio = &moov[tr[1].1..tr[1].1 + tr[1].2];
        let esds = find(audio, &["trak", "mdia", "minf", "stbl", "stsd", "mp4a", "esds"]).unwrap();
        let asc_at = esds.windows(5).position(|w| w == [5, 0x80, 0x80, 0x80, 2]).unwrap() + 5;
        assert_eq!(&esds[asc_at..asc_at + 2], &[0x12, 0x10]);
        let elst = find(audio, &["trak", "edts", "elst"]).unwrap();
        assert_eq!(&elst[8..12], &100u32.to_be_bytes());
    }

    #[test]
    fn size_change_carries_on_codec_change_ends() {
        let path = std::env::temp_dir().join(format!("eufyx-mp4-change-{}.mp4", std::process::id()));
        let mut w = Mp4Writer::create(&path, false).unwrap();
        w.push_video(VideoCodec::H264, true, 0, &au(&[&SPS, &PPS, &[0x65, 1]])).unwrap();
        // 640×480 baseline SPS.
        let big = [0x67, 0x42, 0xC0, 0x1E, 0xF4, 0x05, 0x01, 0xEC, 0x80];
        assert_eq!(crate::annexb::picture_size(VideoCodec::H264, &au(&[&big])), Some((640, 480)));
        assert_eq!(crate::annexb::picture_size(VideoCodec::H264, &au(&[&SPS])), Some((320, 240)));
        w.push_video(VideoCodec::H264, true, 40, &au(&[&big, &PPS, &[0x65, 1]])).unwrap();
        assert!(matches!(w.push_video(VideoCodec::H265, true, 80, &au(&[&[0x40, 1, 5]])), Err(PushError::Changed)));
        let s = w.finish().unwrap();
        assert_eq!(s.video_frames, 2);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn eld_and_restarted_stamps() {
        let path = std::env::temp_dir().join(format!("eufyx-mp4-eld-{}.mp4", std::process::id()));
        let mut w = Mp4Writer::create(&path, true).unwrap();
        w.push_video(VideoCodec::H264, true, 5000, &au(&[&SPS, &PPS, &[0x65, 1]])).unwrap();
        w.push_video(VideoCodec::H264, false, 5040, &au(&[&[0x41, 1]])).unwrap();
        // The stream restarted: stamps from 0 again; they carry on instead.
        w.push_video(VideoCodec::H264, false, 10, &au(&[&[0x41, 2]])).unwrap();
        assert_eq!(w.duration_ms(), 73);
        // From there on at the new clock's own pace.
        w.push_video(VideoCodec::H264, false, 50, &au(&[&[0x41, 3]])).unwrap();
        assert_eq!(w.duration_ms(), 113);
        w.push_audio(AudioCodec::AacEld, 60, &[1, 2, 3]).unwrap();
        w.push_audio(AudioCodec::G711A, 5000, &[1, 2, 3]).unwrap();
        let s = w.finish().unwrap();
        assert_eq!(s.audio_frames, 1);
        let d = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(d.windows(4).any(|w| w == ELD_ASC));
    }
}
