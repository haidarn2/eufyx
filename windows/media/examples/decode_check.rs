//! Decode an Annex-B file through VideoDecoder, read every picture back and compare it with a reference decode
//! (raw NV12 from ffmpeg: `ffmpeg -i in.hevc -f rawvideo -pix_fmt nv12 ref.nv12`). Prints PSNR per frame range
//! and decode timings.
//!
//! cargo run --release --example decode_check -- <file.hevc|file.h264> [ref.nv12]

use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use eufy_core::api::VideoCodec;
use eufy_media::*;

struct L(mpsc::Sender<VideoFrame>);
impl DecoderListener for L {
    fn on_frame(&self, f: VideoFrame) { let _ = self.0.send(f); }
    fn on_error(&self, m: &str) { eprintln!("decoder error: {m}"); }
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let mse: f64 = a.iter().zip(b).map(|(&x, &y)| { let d = x as f64 - y as f64; d * d }).sum::<f64>() / a.len().max(1) as f64;
    if mse == 0.0 { 99.0 } else { 10.0 * (255.0 * 255.0 / mse).log10() }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = &args[1];
    let codec = if path.ends_with(".h264") { VideoCodec::H264 } else { VideoCodec::H265 };
    let data = std::fs::read(path).expect("read");
    let reference = args.get(2).map(|p| std::fs::read(p).expect("read ref"));
    let aus = annexb::split(codec, &data);
    let (w, h) = annexb::picture_size(codec, &aus[0].data).unwrap_or((0, 0));
    println!("{path}: {} access units, {w}x{h}, {:?}", aus.len(), codec);

    let gpu = Gpu::new().expect("gpu");
    println!("GPU: {}", gpu.adapter_name());
    let (tx, rx) = mpsc::channel();
    let dec = VideoDecoder::new(gpu.clone(), Arc::new(L(tx)));
    dec.set_measure(true);
    let frame_size = (w * h * 3 / 2) as usize;
    let mut n_out = 0usize;
    let mut worst = 99.0f64;
    let mut sum = 0.0;
    let mut check = |f: VideoFrame, n_out: &mut usize| {
        if let Some(r) = &reference {
            let got = f.read_nv12(&gpu).expect("readback");
            let off = *n_out * frame_size;
            if off + frame_size <= r.len() && got.len() == frame_size {
                let p = psnr(&got[..(w * h) as usize], &r[off..off + (w * h) as usize]);
                let pc = psnr(&got[(w * h) as usize..], &r[off + (w * h) as usize..off + frame_size]);
                let p = p.min(pc);
                worst = worst.min(p);
                sum += p;
                if p < 40.0 && *n_out < 2000 {
                    println!("frame {n_out}: PSNR {p:.1} dB (ts {})", f.timestamp_ms);
                }
            } else if got.len() != frame_size {
                println!("frame {n_out}: size {}x{} differs", f.width, f.height);
            }
        }
        *n_out += 1;
    };
    let t0 = now_ns();
    for (i, au) in aus.iter().enumerate() {
        dec.submit(codec, au.keyframe, i as i64 * 66, w, h, au.data.clone(), now_ns());
        // Pace a little so every picture is handed out (the decoder only shows the newest of those due).
        if let Ok(f) = rx.recv_timeout(Duration::from_millis(if i < 2 { 2000 } else { 30 })) {
            check(f, &mut n_out);
        }
        while let Ok(f) = rx.try_recv() { check(f, &mut n_out); }
    }
    while let Ok(f) = rx.recv_timeout(Duration::from_millis(300)) { check(f, &mut n_out); }
    let secs = (now_ns() - t0) as f64 / 1e9;
    let st = dec.stats();
    println!(
        "decoder {} (hw {}): in {} out {} dropped {} in {secs:.1} s; decode call {:.2} ms, submit->GPU done {:.2} ms",
        st.decoder, st.hardware, st.frames_in, n_out, st.dropped, st.decode_ms, st.gpu_decode_ms
    );
    if reference.is_some() {
        println!("PSNR vs reference: worst {worst:.1} dB, mean {:.1} dB", sum / n_out.max(1) as f64);
    }
}
