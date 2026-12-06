//! Exercises AudioPlayer's three decode paths at real time, INAUDIBLY (volume 0: only silence reaches the device):
//! AAC-ELD with eufy's exact AudioSpecificConfig (F8 F0 30 00: 16 kHz mono, 480-sample frames, encoded here with
//! FDK), AAC-LC ADTS, and G.711 A-law. Prints the player's stats for each, with jittery arrival.
//!
//! cargo run --release --example audio_check

use std::time::Duration;

use eufy_core::api::AudioCodec;
use eufy_media::*;
use fdk_aac_sys as sys;

/// Raw AAC-ELD frames like eufy's: 16 kHz mono, 480 samples per frame. Returns (ASC, frames).
fn eld_frames(seconds: usize) -> (Vec<u8>, Vec<Vec<u8>>) {
    unsafe {
        let mut h: sys::HANDLE_AACENCODER = std::ptr::null_mut();
        assert_eq!(sys::aacEncOpen(&mut h, 0, 1), 0);
        sys::aacEncoder_SetParam(h, sys::AACENC_PARAM_AACENC_AOT, 39);
        sys::aacEncoder_SetParam(h, sys::AACENC_PARAM_AACENC_SAMPLERATE, 16000);
        sys::aacEncoder_SetParam(h, sys::AACENC_PARAM_AACENC_CHANNELMODE, 1);
        sys::aacEncoder_SetParam(h, sys::AACENC_PARAM_AACENC_GRANULE_LENGTH, 480);
        sys::aacEncoder_SetParam(h, sys::AACENC_PARAM_AACENC_TRANSMUX, 0);
        sys::aacEncoder_SetParam(h, sys::AACENC_PARAM_AACENC_BITRATE, 32000);
        assert_eq!(sys::aacEncEncode(h, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut()), 0);
        let mut info: sys::AACENC_InfoStruct = std::mem::zeroed();
        sys::aacEncInfo(h, &mut info);
        let asc = info.confBuf[..info.confSize as usize].to_vec();
        let n = info.frameLength as usize;
        let mut frames = Vec::new();
        let total = seconds * 16000;
        let mut t = 0;
        while t < total {
            // A quiet 300 Hz tone (it's never played out loud anyway).
            let mut pcm: Vec<i16> = (0..n).map(|i| (((t + i) as f64 * 300.0 * std::f64::consts::TAU / 16000.0).sin() * 3000.0) as i16).collect();
            t += n;
            let mut out = vec![0u8; 1024];
            let mut in_ptr = pcm.as_mut_ptr() as *mut std::ffi::c_void;
            let mut in_id = sys::AACENC_BufferIdentifier_IN_AUDIO_DATA as i32;
            let mut in_size = (n * 2) as i32;
            let mut in_el = 2i32;
            let in_desc = sys::AACENC_BufDesc { numBufs: 1, bufs: &mut in_ptr, bufferIdentifiers: &mut in_id, bufSizes: &mut in_size, bufElSizes: &mut in_el };
            let mut out_ptr = out.as_mut_ptr() as *mut std::ffi::c_void;
            let mut out_id = sys::AACENC_BufferIdentifier_OUT_BITSTREAM_DATA as i32;
            let mut out_size = out.len() as i32;
            let mut out_el = 1i32;
            let out_desc = sys::AACENC_BufDesc { numBufs: 1, bufs: &mut out_ptr, bufferIdentifiers: &mut out_id, bufSizes: &mut out_size, bufElSizes: &mut out_el };
            let in_args = sys::AACENC_InArgs { numInSamples: n as i32, numAncBytes: 0 };
            let mut out_args: sys::AACENC_OutArgs = std::mem::zeroed();
            assert_eq!(sys::aacEncEncode(h, &in_desc, &out_desc, &in_args, &mut out_args), 0);
            if out_args.numOutBytes > 0 {
                frames.push(out[..out_args.numOutBytes as usize].to_vec());
            }
        }
        sys::aacEncClose(&mut h);
        (asc, frames)
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Feed `units` (timestamp step `step_ms`) at real time, in bursts and with jitter, through the sound pacer.
fn run(label: &str, codec: AudioCodec, units: &[Vec<u8>], step_ms: f64) {
    let player = AudioPlayer::new();
    player.set_volume(0.0); // inaudible
    let mut pacer = Pacer::sound();
    let mut rng = Rng(0x2545f4914f6cdd1d);
    let t0 = now_ns();
    for (i, u) in units.iter().enumerate() {
        let ts = 1_000 + (i as f64 * step_ms) as i64;
        // Bursts of 4 with 0-120 ms of jitter, and a 500 ms stall every 5 s.
        let stall = if (ts / 5000) % 2 == 1 && ts % 5000 < 500 { 500.0 } else { 0.0 };
        let due = t0 + ((i as f64 * step_ms + (3 - i % 4) as f64 * step_ms + rng.next() * 120.0 + stall) * 1e6) as i64;
        let now = now_ns();
        if due > now {
            std::thread::sleep(Duration::from_nanos((due - now) as u64));
        }
        pacer.on_arrival(ts, now_ns());
        player.set_target_delay_ms(pacer.jitter_ms());
        player.submit(codec, u.clone(), ts);
    }
    std::thread::sleep(Duration::from_millis(300));
    match player.stats() {
        Some(s) => println!(
            "{label}: {} {} Hz x{} | frames {} dropped {} underruns {} rebuffers {} | queue {} ms, level {} ms, speed {:.2}",
            s.codec, s.rate, s.channels, s.frames, s.dropped, s.underruns, s.rebuffers, s.queue_ms, s.level_ms, s.speed
        ),
        None => println!("{label}: NO OUTPUT (decode failed?)"),
    }
}

fn main() {
    let secs = 8;
    let (asc, eld) = eld_frames(secs);
    println!("FDK ELD encoder ASC {:02X?} (eufy's is [F8, F0, 30, 00]), {} frames", asc, eld.len());
    assert_eq!(asc, vec![0xF8, 0xF0, 0x30, 0x00], "the test encoder should produce eufy's configuration");
    run("AAC-ELD (eufy ASC)", AudioCodec::AacEld, &eld, 30.0);

    let dir = std::env::args().nth(1).or_else(|| std::env::var("EUFY_MEDIA_TEST").ok());
    if let Some(dir) = dir {
        let adts = annexb::adts_frames(&std::fs::read(std::path::Path::new(&dir).join("silence_16k.aac")).expect("silence_16k.aac"));
        let n = (secs * 1000 / 64).min(adts.len());
        run("AAC-LC ADTS", AudioCodec::AacLc, &adts[..n], 64.0);
    }
    // G.711: 20 ms packets of 8 kHz A-law (a quiet tone).
    let alaw: Vec<Vec<u8>> = (0..secs * 50)
        .map(|p| (0..160).map(|i| { let s = (((p * 160 + i) as f64 * 300.0 * std::f64::consts::TAU / 8000.0).sin() * 3000.0) as i16; linear_to_alaw(s) }).collect())
        .collect();
    run("G.711 A-law", AudioCodec::G711A, &alaw, 20.0);
}

fn linear_to_alaw(pcm: i16) -> u8 {
    // Brute force through the decoder's table (fine for a test).
    (0..=255u8).min_by_key(|&c| (alaw(c) as i32 - pcm as i32).abs()).unwrap()
}
