//! Camera sound: AAC-LC (ADTS) and AAC-ELD through Fraunhofer's FDK decoder, G.711 A-law decoded here, out
//! through WASAPI shared mode (event driven, small device buffer). A port of the Android AudioPlayer:
//!
//! It keeps about [`AudioPlayer::set_target_delay_ms`] of sound queued (the sound pacer's jitter estimate, at
//! least 250 ms), steers the queue back to that level by playing slightly faster or slower (±2-8 %, linear
//! resampling), fills real holes in the sound with silence, and drops sound rather than let latency pile up.
//! Playback starts as soon as the first sound arrives (behind a cushion of silence), not once a buffer is full.
//!
//! Windows' AAC decoder MFT rejects AAC-ELD (AOT 39; checked with eufy's AudioSpecificConfig F8 F0 30 00), so
//! both AAC flavours go through FDK (the `fdk-aac` crate, built from its vendored C sources).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use eufy_core::api::AudioCodec;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};

use crate::util::{com_init, mmcss, now_ns};

/// The sound's queue, rate and glitches (the fields of the Android app's `AudioPlayer.Stats`).
#[derive(Clone, Debug, Default)]
pub struct AudioStats {
    pub codec: String,
    pub rate: u32,
    pub channels: u32,
    /// Sound queued now (ours + the device buffer), ms.
    pub queue_ms: i32,
    /// The level the queue is steered to, ms.
    pub level_ms: i32,
    /// Playback rate (1.0 normal; above when draining a long queue, below when filling a short one).
    pub speed: f32,
    pub frames: u64,
    pub dropped: u64,
    /// Times the device asked for sound and the queue was dry.
    pub underruns: u64,
    /// Times the queue ran dry and a cushion of silence was rebuilt.
    pub rebuffers: u64,
    pub muted: bool,
}

const MIN_AUDIO_MS: f64 = 250.0;
const MAX_AUDIO_MS: f64 = 1500.0;

enum Cmd {
    Data(AudioCodec, Vec<u8>, i64),
    Flush,
}

struct Shared {
    cmds: Mutex<VecDeque<Cmd>>,
    event: HANDLE,
    muted: AtomicBool,
    /// Output gain (f32 bits): 1.0 normal, 0.0 silent while still decoding and queueing.
    volume: AtomicU32,
    target_ms: AtomicU64,
    quit: AtomicBool,
    stats: Mutex<Option<AudioStats>>,
}

unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

/// Plays one stream's sound. All methods return at once; decoding and output run on the player's own
/// ("Pro Audio" MMCSS) thread.
pub struct AudioPlayer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Default for AudioPlayer {
    fn default() -> Self { Self::new() }
}

impl AudioPlayer {
    pub fn new() -> AudioPlayer {
        let event = unsafe { CreateEventW(None, false, false, None) }.expect("event");
        let shared = Arc::new(Shared {
            cmds: Mutex::new(VecDeque::new()),
            event,
            muted: AtomicBool::new(false),
            volume: AtomicU32::new(1f32.to_bits()),
            target_ms: AtomicU64::new(150f64.to_bits()),
            quit: AtomicBool::new(false),
            stats: Mutex::new(None),
        });
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("audio".into()).spawn(move || Worker::new(s).run()).expect("audio thread");
        AudioPlayer { shared, thread: Some(thread) }
    }

    /// One unit of sound. `timestamp_ms`: the stream's timestamp (0 when unknown), which shows where its holes are.
    pub fn submit(&self, codec: AudioCodec, data: Vec<u8>, timestamp_ms: i64) {
        if self.muted() {
            return;
        }
        let mut q = self.shared.cmds.lock().unwrap();
        // The thread is stuck (device trouble): don't pile up.
        if q.len() > 200 {
            q.pop_front();
        }
        q.push_back(Cmd::Data(codec, data, timestamp_ms));
        drop(q);
        unsafe { let _ = SetEvent(self.shared.event); }
    }

    /// Forget queued sound (a seek, a pause, a new stream).
    pub fn flush(&self) {
        let mut q = self.shared.cmds.lock().unwrap();
        q.retain(|c| !matches!(c, Cmd::Data(..)));
        q.push_back(Cmd::Flush);
        drop(q);
        unsafe { let _ = SetEvent(self.shared.event); }
    }

    pub fn set_muted(&self, muted: bool) {
        let was = self.shared.muted.swap(muted, Ordering::Relaxed);
        if muted && !was {
            self.flush();
        }
        if let Some(s) = self.shared.stats.lock().unwrap().as_mut() {
            s.muted = muted;
        }
    }
    pub fn muted(&self) -> bool { self.shared.muted.load(Ordering::Relaxed) }

    /// Output gain, 0.0..=1.0. Unlike mute, sound is still decoded, queued and paced at 0 (only silence reaches the
    /// device): for tests and diagnostics that must not be heard.
    pub fn set_volume(&self, volume: f32) { self.shared.volume.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed) }
    pub fn volume(&self) -> f32 { f32::from_bits(self.shared.volume.load(Ordering::Relaxed)) }

    /// How much sound to keep queued (ms): how late sound has been arriving (the sound pacer's jitter).
    pub fn set_target_delay_ms(&self, ms: f64) { self.shared.target_ms.store(ms.to_bits(), Ordering::Relaxed) }

    /// None before any sound.
    pub fn stats(&self) -> Option<AudioStats> { self.shared.stats.lock().unwrap().clone() }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Relaxed);
        unsafe { let _ = SetEvent(self.shared.event); }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe { let _ = CloseHandle(self.shared.event); }
    }
}

struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    buffer_frames: u32,
    rate: u32,
    channels: u32,
    device_id: String,
}

enum Dec {
    Adts(fdk_aac::dec::Decoder),
    Eld(fdk_aac::dec::Decoder),
}

struct Worker {
    s: Arc<Shared>,
    dec: Option<Dec>,
    codec_label: &'static str,
    out: Option<Output>,
    /// Interleaved 16-bit PCM at the output's rate.
    queue: VecDeque<i16>,
    frac: f64,
    speed: f32,
    pcm: Vec<i16>,
    // Arrival-side policy (as Android's writePcm).
    last_ts: i64,
    last_dur_ms: f64,
    last_write_ms: i64,
    started_ms: i64,
    written: u64,
    need_lead: bool,
    dry: bool,
    playing: bool,
    // Stats.
    frames: u64,
    dropped: u64,
    underruns: u64,
    rebuffers: u64,
    holes: u64,
    last_device_check_ms: i64,
    stat_at_ms: i64,
    stat_min_q: f64,
    stat_max_q: f64,
}

fn ms_now() -> i64 { now_ns() / 1_000_000 }

impl Worker {
    fn new(s: Arc<Shared>) -> Worker {
        Worker {
            s,
            dec: None,
            codec_label: "",
            out: None,
            queue: VecDeque::with_capacity(48_000),
            frac: 0.0,
            speed: 1.0,
            pcm: vec![0; 2048 * 8],
            last_ts: 0,
            last_dur_ms: 0.0,
            last_write_ms: 0,
            started_ms: 0,
            written: 0,
            need_lead: true,
            dry: false,
            playing: false,
            frames: 0,
            dropped: 0,
            underruns: 0,
            rebuffers: 0,
            holes: 0,
            last_device_check_ms: 0,
            stat_at_ms: 0,
            stat_min_q: f64::MAX,
            stat_max_q: 0.0,
        }
    }

    fn run(mut self) {
        com_init();
        mmcss("Pro Audio");
        loop {
            let timeout = if self.out.is_some() { 500 } else { u32::MAX };
            let r = unsafe { WaitForSingleObject(self.s.event, timeout) };
            if self.s.quit.load(Ordering::Relaxed) {
                break;
            }
            loop {
                let cmd = self.s.cmds.lock().unwrap().pop_front();
                match cmd {
                    Some(Cmd::Data(codec, data, ts)) => self.on_data(codec, &data, ts),
                    Some(Cmd::Flush) => self.flush(),
                    None => break,
                }
            }
            if self.out.is_some() {
                self.fill();
                let now = ms_now();
                if r == WAIT_TIMEOUT || now - self.last_device_check_ms > 2000 {
                    self.last_device_check_ms = now;
                    self.check_device();
                }
            }
        }
        if let Some(o) = self.out.take() {
            unsafe { let _ = o.client.Stop(); }
        }
    }

    fn flush(&mut self) {
        self.queue.clear();
        self.frac = 0.0;
        self.last_ts = 0;
        self.need_lead = true;
        self.dry = false;
        self.playing = false;
        self.dec = None;
        if let Some(o) = &self.out {
            unsafe {
                let _ = o.client.Stop();
                let _ = o.client.Reset();
                let _ = o.client.Start();
            }
        }
    }

    fn on_data(&mut self, codec: AudioCodec, data: &[u8], ts: i64) {
        if self.s.muted.load(Ordering::Relaxed) || data.is_empty() {
            return;
        }
        match codec {
            AudioCodec::G711A => {
                let pcm: Vec<i16> = data.iter().map(|&b| alaw(b)).collect();
                self.codec_label = "g711a";
                self.write_pcm(&pcm, 8000, 1, ts);
            }
            AudioCodec::AacLc => self.decode_aac(data, ts, false),
            AudioCodec::AacEld => self.decode_aac(data, ts, true),
        }
    }

    fn decode_aac(&mut self, data: &[u8], ts: i64, eld: bool) {
        use fdk_aac::dec::{Decoder, DecoderError, Transport};
        let ok = matches!((&self.dec, eld), (Some(Dec::Eld(_)), true) | (Some(Dec::Adts(_)), false));
        if !ok {
            self.dec = Some(if eld {
                let mut d = Decoder::new(Transport::Raw);
                if d.config_raw(&[0xF8, 0xF0, 0x30, 0x00]).is_err() {
                    crate::decoder::log("audio: AAC-ELD config refused");
                    self.dec = None;
                    return;
                }
                Dec::Eld(d)
            } else {
                Dec::Adts(Decoder::new(Transport::Adts))
            });
            self.codec_label = if eld { "aac-eld" } else { "aac-lc" };
        }
        let d = match self.dec.as_mut().unwrap() { Dec::Adts(d) | Dec::Eld(d) => d };
        if d.fill(data).is_err() {
            self.dec = None;
            return;
        }
        let mut first = true;
        loop {
            let mut pcm = std::mem::take(&mut self.pcm);
            let r = {
                let d = match self.dec.as_mut().unwrap() { Dec::Adts(d) | Dec::Eld(d) => d };
                d.decode_frame(&mut pcm).map(|_| {
                    let si = d.stream_info();
                    (d.decoded_frame_size(), si.sampleRate as u32, si.numChannels as u32, si.frameSize as i64)
                })
            };
            match r {
                Ok((n, rate, ch, frame)) if rate > 0 && ch > 0 => {
                    // Several frames in one unit: later ones are later in time.
                    let t = if first || ts == 0 { ts } else { ts + frame * 1000 / rate as i64 };
                    self.write_pcm(&pcm[..n.min(pcm.len())], rate, ch, t);
                    first = false;
                }
                Ok(_) => {}
                Err(e) if e == DecoderError::NOT_ENOUGH_BITS => {
                    self.pcm = pcm;
                    break;
                }
                Err(e) => {
                    crate::decoder::log(&format!("audio: AAC frame failed: {e}"));
                    self.pcm = pcm;
                    self.dec = None;
                    break;
                }
            }
            self.pcm = pcm;
            if eld {
                break; // one raw access unit, one frame
            }
        }
    }

    fn level(&self) -> f64 { f64::from_bits(self.s.target_ms.load(Ordering::Relaxed)).clamp(MIN_AUDIO_MS, MAX_AUDIO_MS) }

    fn queued_ms(&self) -> f64 {
        let Some(o) = &self.out else { return 0.0 };
        let pad = unsafe { o.client.GetCurrentPadding() }.unwrap_or(0) as f64;
        let ours = self.queue.len() as f64 / o.channels as f64;
        (ours + pad) * 1000.0 / o.rate as f64
    }

    fn push_silence(&mut self, ms: f64) {
        let Some(o) = &self.out else { return };
        let n = ((ms / 1000.0) * o.rate as f64) as usize * o.channels as usize;
        self.queue.extend(std::iter::repeat_n(0i16, n));
        self.written += (n / o.channels as usize) as u64;
    }

    fn write_pcm(&mut self, pcm: &[i16], rate: u32, channels: u32, ts: i64) {
        if pcm.is_empty() {
            return;
        }
        if !self.ensure_output(rate, channels) {
            return;
        }
        let now = ms_now();
        let floor = self.level();
        if self.need_lead {
            // Start a little behind so sound lines up with the delayed picture, and play at once.
            self.need_lead = false;
            self.push_silence(floor);
        }
        let queued = self.queued_ms();
        self.stat_min_q = self.stat_min_q.min(queued);
        self.stat_max_q = self.stat_max_q.max(queued);
        if self.stat_at_ms == 0 { self.stat_at_ms = now; }
        if now - self.stat_at_ms >= 10_000 {
            crate::decoder::log(&format!(
                "audio: {} frames, {} dropped, {} underruns, {} restarts, {} holes, queue {:.0}-{:.0} ms, aim {:.0} ms",
                self.frames, self.dropped, self.underruns, self.rebuffers, self.holes, self.stat_min_q, self.stat_max_q, floor
            ));
            self.stat_at_ms = now;
            self.stat_min_q = f64::MAX;
            self.stat_max_q = 0.0;
        }
        let dur_ms = (pcm.len() / channels as usize) as f64 * 1000.0 / rate as f64;
        // A hole in the sound itself: its timestamps jump. Fill it with silence (only what real time hasn't covered
        // already: sound that's merely late is a burst, not a hole).
        if ts > 0 && self.last_ts > 0 {
            let hole = (ts - self.last_ts) as f64 - self.last_dur_ms;
            let arrival_gap = (now - self.last_write_ms) as f64;
            let fill = hole - (arrival_gap - self.last_dur_ms).max(0.0);
            if (150.0..=5000.0).contains(&hole) && fill >= 150.0 {
                let room = (floor - queued).max(0.0);
                if room >= 50.0 {
                    self.holes += 1;
                    self.push_silence(fill.min(2000.0).min(room));
                }
            }
        }
        if ts > 0 {
            self.last_ts = ts;
            self.last_dur_ms = dur_ms;
        }
        self.last_write_ms = now;
        let settled = now - self.started_ms > 5000;
        if queued > floor + if settled { 1500.0 } else { 300.0 } {
            self.dropped += 1;
            self.publish(queued, floor);
            return;
        }
        let want = if queued > floor + 600.0 {
            1.08
        } else if queued > floor + 300.0 {
            1.05
        } else if queued > floor + 150.0 {
            1.02
        } else if queued < floor * 0.5 {
            0.97
        } else if self.speed > 1.0 && queued < floor + 50.0 {
            1.0
        } else if self.speed < 1.0 && queued > floor * 0.85 {
            1.0
        } else {
            self.speed
        };
        self.speed = want;
        // Ran dry (a stall longer than the queue covered): build the cushion back up rather than stutter.
        if queued < 5.0 && self.written > 0 {
            self.rebuffers += 1;
            self.push_silence(floor * 0.6);
        }
        self.queue.extend(pcm.iter().copied());
        self.written += (pcm.len() / channels as usize) as u64;
        self.frames += 1;
        self.playing = true;
        self.publish(queued, floor);
        self.fill();
    }

    fn publish(&mut self, queued: f64, floor: f64) {
        let Some(o) = &self.out else { return };
        *self.s.stats.lock().unwrap() = Some(AudioStats {
            codec: self.codec_label.to_string(),
            rate: o.rate,
            channels: o.channels,
            queue_ms: queued as i32,
            level_ms: floor as i32,
            speed: self.speed,
            frames: self.frames,
            dropped: self.dropped,
            underruns: self.underruns,
            rebuffers: self.rebuffers,
            muted: self.s.muted.load(Ordering::Relaxed),
        });
    }

    /// Move queued sound into the device buffer (at `speed`, linear interpolation when not 1.0).
    fn fill(&mut self) {
        let Some(o) = &self.out else { return };
        let ch = o.channels as usize;
        let r = unsafe {
            let pad = match o.client.GetCurrentPadding() {
                Ok(p) => p,
                Err(_) => return self.lost(),
            };
            let avail = o.buffer_frames.saturating_sub(pad) as usize;
            if avail == 0 {
                return;
            }
            let p = match o.render.GetBuffer(avail as u32) {
                Ok(p) => p as *mut i16,
                Err(_) => return self.lost(),
            };
            let dst = std::slice::from_raw_parts_mut(p, avail * ch);
            let have = self.queue.len() / ch;
            let mut produced = 0usize;
            if (self.speed - 1.0).abs() < 1e-6 {
                produced = have.min(avail);
                for (d, s) in dst[..produced * ch].iter_mut().zip(self.queue.drain(..produced * ch)) {
                    *d = s;
                }
            } else {
                let step = self.speed as f64;
                while produced < avail {
                    let i = self.frac as usize;
                    if i + 1 >= have {
                        break;
                    }
                    let t = self.frac - i as f64;
                    for c in 0..ch {
                        let a = self.queue[i * ch + c] as f64;
                        let b = self.queue[(i + 1) * ch + c] as f64;
                        dst[produced * ch + c] = (a + (b - a) * t) as i16;
                    }
                    produced += 1;
                    self.frac += step;
                }
                let used = (self.frac as usize).min(have);
                self.queue.drain(..used * ch);
                self.frac -= used as f64;
            }
            for d in &mut dst[produced * ch..] {
                *d = 0;
            }
            let gain = f32::from_bits(self.s.volume.load(Ordering::Relaxed));
            let silent = gain <= 0.0;
            if silent {
                dst.fill(0);
            } else if gain < 1.0 {
                for d in &mut dst[..produced * ch] {
                    *d = (*d as f32 * gain) as i16;
                }
            }
            if produced < avail && self.playing {
                if !self.dry {
                    self.underruns += 1;
                }
                self.dry = true;
            } else if produced > 0 {
                self.dry = false;
            }
            o.render.ReleaseBuffer(avail as u32, if produced == 0 || silent { AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 } else { 0 })
        };
        if r.is_err() {
            self.lost();
        }
    }

    /// The device went away (unplugged, default changed, audio service restarted): rebuild on the next sound.
    fn lost(&mut self) {
        crate::decoder::log("audio: output lost; rebuilding it");
        self.out = None;
        self.queue.clear();
        self.need_lead = true;
    }

    fn check_device(&mut self) {
        let Some(o) = &self.out else { return };
        if default_device_id().is_some_and(|id| id != o.device_id) {
            crate::decoder::log("audio: default output changed; moving to it");
            if let Some(o) = self.out.take() {
                unsafe { let _ = o.client.Stop(); }
            }
            self.queue.clear();
            self.need_lead = true;
        }
    }

    fn ensure_output(&mut self, rate: u32, channels: u32) -> bool {
        if let Some(o) = &self.out {
            if o.rate == rate && o.channels == channels {
                return true;
            }
            unsafe { let _ = o.client.Stop(); }
            self.out = None;
            self.queue.clear();
        }
        match open_output(self.s.event, rate, channels) {
            Ok(o) => {
                crate::decoder::log(&format!("audio: WASAPI {} Hz x {} (codec {}), device buffer {} frames", rate, channels, self.codec_label, o.buffer_frames));
                self.out = Some(o);
                self.started_ms = ms_now();
                self.speed = 1.0;
                self.frac = 0.0;
                self.need_lead = true;
                self.written = 0;
                self.dry = false;
                true
            }
            Err(e) => {
                crate::decoder::log(&format!("audio: no output: {e}"));
                false
            }
        }
    }
}

fn default_device() -> windows::core::Result<IMMDevice> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        en.GetDefaultAudioEndpoint(eRender, eConsole)
    }
}

fn device_id(d: &IMMDevice) -> String {
    unsafe {
        match d.GetId() {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                s
            }
            Err(_) => String::new(),
        }
    }
}

fn default_device_id() -> Option<String> { default_device().ok().map(|d| device_id(&d)) }

fn open_output(event: HANDLE, rate: u32, channels: u32) -> windows::core::Result<Output> {
    unsafe {
        let dev = default_device()?;
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let wfx = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: channels as u16,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * channels * 2,
            nBlockAlign: (channels * 2) as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // 20 ms device buffer: the queue (and its policy) lives on our side.
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &wfx, None)?;
        client.SetEventHandle(event)?;
        let buffer_frames = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        client.Start()?;
        Ok(Output { client, render, buffer_frames, rate, channels, device_id: device_id(&dev) })
    }
}

/// G.711 A-law → 16-bit linear.
pub fn alaw(b: u8) -> i16 {
    let a = b ^ 0x55;
    let mut t = ((a & 0x0f) as i32) << 4;
    let seg = (a & 0x70) >> 4;
    t = match seg {
        0 => t + 8,
        1 => t + 0x108,
        _ => (t + 0x108) << (seg - 1),
    };
    (if a & 0x80 != 0 { t } else { -t }) as i16
}

#[cfg(test)]
mod tests {
    #[test]
    fn alaw_table() {
        // 0xD5 is the A-law code for the smallest positive value; 0x55 the smallest negative.
        assert_eq!(super::alaw(0xD5), 8);
        assert_eq!(super::alaw(0x55), -8);
        assert_eq!(super::alaw(0xAA), 32256);
    }
}
