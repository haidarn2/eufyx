//! Record a camera's live stream to MP4 with [`Recorder`] (read-only on the camera's side: it only watches), then
//! open the file with Windows' own Media Foundation source reader and list what it finds: each stream's type and
//! its samples, so a file our muxer wrote is known to play in Windows.
//!
//! cargo run --release --example record_check -- <sn> <seconds> <out.mp4>
//! cargo run --release --example record_check -- --file <in.mp4>       (check an existing file only)
//!
//! EUFY_SESSION overrides the session file (read-only).

use std::sync::Arc;
use std::time::Duration;

use eufy_core::*;
use eufy_media::Recorder;
use windows::core::HSTRING;
use windows::Win32::Media::MediaFoundation::*;

fn check(path: &str) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).expect("MFStartup");
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None).expect("Media Foundation couldn't open the file");
        let mut i = 0u32;
        while let Ok(mt) = reader.GetNativeMediaType(i, 0) {
            let kind = mt.GetGUID(&MF_MT_MAJOR_TYPE).ok();
            let sub = mt.GetGUID(&MF_MT_SUBTYPE).ok();
            let name = |g: Option<windows::core::GUID>| match g {
                Some(g) if g == MFMediaType_Video => "video".to_string(),
                Some(g) if g == MFMediaType_Audio => "audio".to_string(),
                Some(g) if g == MFVideoFormat_H264 => "H.264".to_string(),
                Some(g) if g == MFVideoFormat_HEVC => "H.265".to_string(),
                Some(g) if g == MFAudioFormat_AAC => "AAC".to_string(),
                Some(g) => format!("{g:?}"),
                None => "?".to_string(),
            };
            let size = mt.GetUINT64(&MF_MT_FRAME_SIZE).ok().map(|v| ((v >> 32) as u32, v as u32));
            println!("stream {i}: {} {} {:?}", name(kind), name(sub), size);
            i += 1;
        }
        let streams = i;
        let mut counts = vec![0u32; streams as usize];
        let mut last = vec![0i64; streams as usize];
        let mut ended = vec![false; streams as usize];
        while ended.iter().any(|e| !e) {
            let (mut idx, mut flags, mut ts) = (0u32, 0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            if reader.ReadSample(MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut idx), Some(&mut flags), Some(&mut ts), Some(&mut sample)).is_err() {
                println!("read error");
                break;
            }
            let ix = idx as usize;
            if ix >= counts.len() { break; }
            if sample.is_some() {
                counts[ix] += 1;
                last[ix] = ts;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 { ended[ix] = true; }
        }
        for s in 0..streams as usize {
            println!("stream {s}: {} samples, last at {:.2} s", counts[s], last[s] as f64 / 1e7);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--file") {
        check(&args[1]);
        return;
    }
    let sn = args.first().expect("sn").clone();
    let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(8);
    let out = args.get(2).expect("out.mp4").clone();
    let session = std::env::var("EUFY_SESSION").unwrap_or_else(|_| "C:/Users/you/Documents/eufy-fix/.eufy-session.json".into());
    let log: Log = Arc::new(|_s: &str| {});
    let b = Backend::new(Arc::new(FileSessionStore::new(session, true)), Some(Arc::new(MemorySessionStore::default())), log);
    block_on(b.devices(false)).expect("devices");
    let rec = Recorder::start(std::path::Path::new(&out), true).expect("create file");
    let t0 = std::time::Instant::now();
    let h = b.live(&sn, Arc::new(Timed { rec: rec.clone(), t0, first: std::sync::Mutex::new((None, None)) }), true);
    std::thread::sleep(Duration::from_secs(secs));
    h.close();
    rec.stop();
    let st = loop {
        let s = rec.status();
        if s.done.is_some() { break s; }
        std::thread::sleep(Duration::from_millis(50));
    };
    println!("recorded: {:?}", st.done);
    b.close();
    if matches!(st.done, Some(Ok(_))) { check(&out); }
}

/// Notes when the first frame and the first keyframe arrived, and passes everything on to the recorder.
struct Timed {
    rec: Arc<Recorder>,
    t0: std::time::Instant,
    first: std::sync::Mutex<(Option<u128>, Option<u128>)>,
}

impl MediaSink for Timed {
    fn on_video(&self, codec: VideoCodec, keyframe: bool, ts: i64, w: u32, h: u32, data: Vec<u8>) {
        let mut f = self.first.lock().unwrap();
        let ms = self.t0.elapsed().as_millis();
        if f.0.is_none() { f.0 = Some(ms); println!("first frame at {ms} ms ({codec:?} {w}x{h}, key {keyframe})"); }
        if keyframe && f.1.is_none() { f.1 = Some(ms); println!("first keyframe at {ms} ms"); }
        self.rec.on_video(codec, keyframe, ts, w, h, data);
    }
    fn on_audio(&self, ts: i64, data: Vec<u8>, codec: AudioCodec) { self.rec.on_audio(ts, data, codec) }
    fn on_end(&self, e: Option<String>) { println!("stream ended: {e:?}"); }
}

/// The backend's futures run on its own runtime: a parked thread is enough to wait for one.
fn block_on<F: std::future::Future>(f: F) -> F::Output {
    struct W(std::thread::Thread);
    impl std::task::Wake for W {
        fn wake(self: Arc<Self>) { self.0.unpark() }
    }
    let waker = std::task::Waker::from(Arc::new(W(std::thread::current())));
    let mut cx = std::task::Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; }
        std::thread::park();
    }
}
