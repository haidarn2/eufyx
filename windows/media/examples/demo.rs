//! eufy-media demo: a raw Win32 window with a flip-model, waitable swap chain, showing synthetic camera streams
//! through StreamPlayer exactly as the app will: a fake "network" thread delivers access units and sound at real
//! time with jitter, Wi-Fi-like stalls and sound lagging the picture; the player paces, decodes on the GPU and the
//! window draws the newest frame with VideoRenderer when told a new one is due.
//!
//! The scripted run covers: H.265 1280x1440, a seek (flush), a seek into 2688x3040 footage (size change), a switch
//! to H.264, an H.264 size change (1280x1440 -> 1920x1080), mute/unmute, and the app's layouts (whole frame, one lens,
//! pan/zoom, two lenses side by side). It prints measurements once a second and a summary at the end.
//!
//! Test files (made by ffmpeg, see the crate's notes) are read from $EUFY_MEDIA_TEST or the first argument.
//!
//! cargo run --release --example demo -- [dir] [--seconds N] [--no-measure] [--no-jitter]
//! Sound is decoded and paced but played at volume 0 (inaudible).
//! Keys: 1 frame, 2 top lens, 3 bottom lens, 4 side by side, 5 zoom, S seek back 10 s, M mute, Esc quit.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use eufy_core::api::{AudioCodec, MediaSink, StreamHandle, VideoCodec};
use eufy_media::*;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ---------------------------------------------------------------------------------------------------------------
// The fake network stream

#[derive(Clone)]
struct VItem {
    ts: i64,
    codec: VideoCodec,
    key: bool,
    w: u32,
    h: u32,
    data: Arc<Vec<u8>>,
}

struct Media {
    video: Vec<VItem>,
    audio: Vec<(i64, Arc<Vec<u8>>)>,
    /// (start ts, label) of each segment.
    segments: Vec<(i64, String)>,
}

const FPS_MS: f64 = 1000.0 / 15.0;
const BASE_TS: i64 = 1_765_000_000_000; // recorded epoch ms, like 24/7 playback

fn load_media(dir: &Path) -> Media {
    let playlist: [(&str, VideoCodec); 4] = [
        ("s4_hevc_1280x1440.hevc", VideoCodec::H265),
        ("s4_hevc_2688x3040.hevc", VideoCodec::H265),
        ("h264_1280x1440.h264", VideoCodec::H264),
        // (B-frame streams are checked by decode_check: this fake stream stamps frames in decode order.)
        ("h264_1920x1080.h264", VideoCodec::H264),
    ];
    let mut video = Vec::new();
    let mut segments = Vec::new();
    let mut n = 0i64;
    for (name, codec) in playlist {
        let data = std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{}: {e}", dir.join(name).display()));
        let aus = annexb::split(codec, &data);
        let (w, h) = annexb::picture_size(codec, &aus[0].data).unwrap_or((0, 0));
        segments.push((BASE_TS + (n as f64 * FPS_MS) as i64, format!("{name} ({w}x{h})")));
        for au in aus {
            video.push(VItem { ts: BASE_TS + (n as f64 * FPS_MS) as i64, codec, key: au.keyframe, w, h, data: Arc::new(au.data) });
            n += 1;
        }
    }
    let end = video.last().unwrap().ts;
    let aac = annexb::adts_frames(&std::fs::read(dir.join("silence_16k.aac")).expect("silence_16k.aac"));
    let mut audio = Vec::new();
    let mut k = 0i64;
    while BASE_TS + k * 64 <= end {
        audio.push((BASE_TS + k * 64, Arc::new(aac[(k as usize) % aac.len()].clone())));
        k += 1;
    }
    Media { video, audio, segments }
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

enum Cmd {
    Seek(i64),
    Close,
}

struct SourceShared {
    cmd: Mutex<VecDeque<Cmd>>,
    cv: Condvar,
}

/// Plays `media` into a sink at real time with jitter, like a HomeBase 24/7 stream over Wi-Fi.
struct FakeStream {
    shared: Arc<SourceShared>,
}

impl FakeStream {
    fn open(media: Arc<Media>, sink: Arc<dyn MediaSink>, start_ts: i64, jitter: bool) -> FakeStream {
        let shared = Arc::new(SourceShared { cmd: Mutex::new(VecDeque::new()), cv: Condvar::new() });
        let s = shared.clone();
        std::thread::Builder::new().name("fake-network".into()).spawn(move || run_source(media, sink, start_ts, jitter, s)).unwrap();
        FakeStream { shared }
    }
}

impl StreamHandle for FakeStream {
    fn seek(&self, timestamp_ms: i64, _hold: bool) {
        self.shared.cmd.lock().unwrap().push_back(Cmd::Seek(timestamp_ms));
        self.shared.cv.notify_one();
    }
    fn close(&self) {
        self.shared.cmd.lock().unwrap().push_back(Cmd::Close);
        self.shared.cv.notify_one();
    }
}

fn run_source(media: Arc<Media>, sink: Arc<dyn MediaSink>, start_ts: i64, jitter: bool, s: Arc<SourceShared>) {
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let keyframe_at = |ts: i64| -> usize {
        let i = media.video.partition_point(|v| v.ts <= ts).saturating_sub(1);
        (0..=i).rev().find(|&j| media.video[j].key).unwrap_or(0)
    };
    let mut vi = keyframe_at(start_ts);
    let mut ai = media.audio.partition_point(|a| a.0 < media.video[vi].ts);
    let mut t0 = now_ns();
    let mut ts0 = media.video[vi].ts;
    let (mut due_v, mut due_a) = (0i64, 0i64);
    let mut stall_until = 0i64;
    let mut next_stall = t0 + 7_000_000_000;
    // Some HomeBase latency before the first frame.
    std::thread::sleep(std::time::Duration::from_millis(150));
    t0 = now_ns();
    loop {
        // Commands.
        let cmd = s.cmd.lock().unwrap().pop_front();
        match cmd {
            Some(Cmd::Close) => return,
            Some(Cmd::Seek(ts)) => {
                // The HomeBase takes a while to start older footage, then streams from the keyframe before it.
                std::thread::sleep(std::time::Duration::from_millis(250));
                sink.on_flush();
                vi = keyframe_at(ts);
                ai = media.audio.partition_point(|a| a.0 < media.video[vi].ts);
                t0 = now_ns();
                ts0 = media.video[vi].ts;
                due_v = 0;
                due_a = 0;
                continue;
            }
            None => {}
        }
        if vi >= media.video.len() {
            sink.on_end(None);
            let g = s.cmd.lock().unwrap();
            drop(s.cv.wait_while(g, |q| q.is_empty()));
            continue;
        }
        let now = now_ns();
        // Wi-Fi: small jitter on every frame, and every ~7-10 s a stall of 0.3-0.7 s, then a burst.
        if jitter && now >= next_stall {
            stall_until = now + (300.0 + rng.next() * 400.0) as i64 * 1_000_000;
            next_stall = now + (7_000.0 + rng.next() * 3_000.0) as i64 * 1_000_000;
        }
        if due_v == 0 {
            let v = &media.video[vi];
            let ideal = t0 + (v.ts - ts0) * 1_000_000;
            let j = if jitter { (rng.next() * 30.0) as i64 * 1_000_000 } else { 0 };
            due_v = (ideal + j).max(if ideal < stall_until { stall_until } else { 0 });
        }
        if due_a == 0 && ai < media.audio.len() {
            let a = &media.audio[ai];
            let ideal = t0 + (a.0 - ts0) * 1_000_000;
            // Sound lags the picture by 0.1-0.6 s (drifting), and comes in bursts of three.
            let lag = if jitter { 350.0 + 250.0 * ((a.0 - BASE_TS) as f64 / 20_000.0 * std::f64::consts::TAU).sin() } else { 100.0 };
            let burst = if jitter { ((ai % 3) as f64 * -64.0 + 128.0) as i64 } else { 0 };
            due_a = (ideal + ((lag as i64 + burst) * 1_000_000)).max(if ideal < stall_until { stall_until } else { 0 });
        }
        let next = if due_a != 0 { due_v.min(due_a) } else { due_v };
        if next > now {
            let g = s.cmd.lock().unwrap();
            drop(s.cv.wait_timeout_while(g, std::time::Duration::from_nanos((next - now) as u64), |q| q.is_empty()));
            continue;
        }
        if next == due_v {
            let v = &media.video[vi];
            sink.on_video(v.codec, v.key, v.ts, v.w, v.h, (*v.data).clone());
            vi += 1;
            due_v = 0;
        } else {
            let a = &media.audio[ai];
            sink.on_audio(a.0, (*a.1).clone(), AudioCodec::AacLc);
            ai += 1;
            due_a = 0;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Measurements

#[derive(Default)]
struct Samples(Vec<f64>);
impl Samples {
    fn add(&mut self, v: f64) { self.0.push(v) }
    fn pct(&self, p: f64) -> f64 {
        if self.0.is_empty() { return f64::NAN; }
        let mut v = self.0.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() as f64 - 1.0) * p).round() as usize]
    }
    fn mean(&self) -> f64 { self.0.iter().sum::<f64>() / self.0.len().max(1) as f64 }
    fn summary(&self) -> String { format!("mean {:.2}  p50 {:.2}  p95 {:.2}  max {:.2}  (n={})", self.mean(), self.pct(0.5), self.pct(0.95), self.pct(1.0), self.0.len()) }
}

fn filetime(f: FILETIME) -> i64 { ((f.dwHighDateTime as i64) << 32) | f.dwLowDateTime as i64 }

/// Process CPU time (100 ns units).
fn cpu_time() -> i64 {
    let (mut c, mut e, mut k, mut u) = Default::default();
    unsafe { let _ = GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u); }
    filetime(k) + filetime(u)
}

/// This process's use of a GPU engine type ("VideoDecode", "3D"), %, from the GPU Engine performance counters.
struct GpuCounter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl GpuCounter {
    fn new(engine: &str) -> Option<GpuCounter> {
        unsafe {
            let mut q = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut q) != 0 { return None; }
            let path = format!("\\GPU Engine(pid_{}_*engtype_{})\\Utilization Percentage\0", std::process::id(), engine);
            let wide: Vec<u16> = path.encode_utf16().collect();
            let mut c = PDH_HCOUNTER::default();
            if PdhAddEnglishCounterW(q, PCWSTR(wide.as_ptr()), 0, &mut c) != 0 { return None; }
            PdhCollectQueryData(q);
            Some(GpuCounter { query: q, counter: c })
        }
    }
    fn sample(&self) -> Option<f64> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 { return None; }
            let (mut size, mut count) = (0u32, 0u32);
            let _ = PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
            if size == 0 { return Some(0.0); }
            let mut buf = vec![0u8; size as usize];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) != 0 { return None; }
            let s = std::slice::from_raw_parts(items, count as usize);
            Some(s.iter().map(|i| i.FmtValue.Anonymous.doubleValue).sum())
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Window

static RESIZED: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);
static KEY: AtomicU32 = AtomicU32::new(0);

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SIZE => {
                RESIZED.store(true, Ordering::Relaxed);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                KEY.store(wp.0 as u32, Ordering::Relaxed);
                LRESULT(0)
            }
            WM_DESTROY => {
                QUIT.store(true, Ordering::Relaxed);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Layout {
    Frame,
    Top,
    Bottom,
    SideBySide,
    Zoom,
}

fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    unsafe { let _ = GetClientRect(hwnd, &mut r); }
    (((r.right - r.left).max(1)) as u32, ((r.bottom - r.top).max(1)) as u32)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with("--") && Path::new(a).is_dir())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("EUFY_MEDIA_TEST").map(PathBuf::from))
        .expect("give the test file directory (or set EUFY_MEDIA_TEST)");
    let seconds: f64 = args.iter().position(|a| a == "--seconds").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(90.0);
    let start_at: f64 = args.iter().position(|a| a == "--start").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let measure = !args.iter().any(|a| a == "--no-measure");
    let jitter = !args.iter().any(|a| a == "--no-jitter");
    let scripted = !args.iter().any(|a| a == "--manual");

    let media = Arc::new(load_media(&dir));
    println!("loaded {} video access units, {} sound frames", media.video.len(), media.audio.len());
    for (ts, label) in &media.segments {
        println!("  segment at +{:.1} s: {label}", (ts - BASE_TS) as f64 / 1000.0);
    }

    // The device, the window and its swap chain.
    let gpu = Gpu::new().expect("D3D11 device");
    println!("GPU: {} (feature level {:x})", gpu.adapter_name(), gpu.feature_level().0);
    let hwnd = unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: w!("eufyx-media-demo"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("eufyx-media-demo"),
            w!("eufyX media demo"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            900,
            None,
            None,
            Some(inst.into()),
            None,
        )
        .unwrap()
    };
    let factory = gpu.dxgi_factory().unwrap();
    let (mut width, mut height) = client_size(hwnd);
    let sc_flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
    let swap: IDXGISwapChain2 = unsafe {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: sc_flags.0 as u32,
            Stereo: false.into(),
        };
        factory.CreateSwapChainForHwnd(gpu.device(), hwnd, &desc, None, None).unwrap().cast().unwrap()
    };
    unsafe { swap.SetMaximumFrameLatency(1).unwrap() };
    let waitable = unsafe { swap.GetFrameLatencyWaitableObject() };
    let make_rtv = |swap: &IDXGISwapChain2| -> ID3D11RenderTargetView {
        unsafe {
            let bb: ID3D11Texture2D = swap.GetBuffer(0).unwrap();
            let mut rtv = None;
            gpu.device().CreateRenderTargetView(&bb, None, Some(&mut rtv)).unwrap();
            rtv.unwrap()
        }
    };
    let mut rtv = Some(make_rtv(&swap));
    let renderer = VideoRenderer::new(gpu.device()).expect("renderer");

    // The player, told to wake the window when a frame is due.
    let frame_event = unsafe { CreateEventW(None, false, false, None).unwrap() };
    let player = StreamPlayer::new(gpu.clone());
    player.set_measure(measure);
    // Inaudible: the sound is decoded, queued and paced (its stats are real), but only silence reaches the device.
    player.set_volume(0.0);
    let ev = frame_event.0 as usize;
    player.set_frame_callback(Some(Box::new(move || unsafe { let _ = SetEvent(HANDLE(ev as *mut _)); })));
    let m2 = media.clone();
    let start_ts = BASE_TS + (start_at * 1000.0) as i64;
    player.play(1, None, move |sink| Box::new(FakeStream::open(m2, sink, start_ts, jitter)));

    // Script: (at seconds, action).
    let custom: Option<Vec<(f64, String)>> = args.iter().position(|a| a == "--script").and_then(|i| args.get(i + 1)).map(|s| {
        s.split(',').filter_map(|p| { let (t, a) = p.split_once(':')?; Some((t.trim().parse().ok()?, a.trim().to_string())) }).collect()
    });
    let script: Vec<(f64, String)> = if let Some(c) = custom {
        c
    } else if scripted {
        vec![
            (4.0, "layout top"),
            (8.0, "layout side"),
            (12.0, "seek 5"),
            (16.0, "layout zoom"),
            (20.0, "seek 31"),
            (24.0, "layout frame"),
            (28.0, "mute"),
            (31.0, "unmute"),
            (34.0, "seek 69"),
            (38.0, "layout bottom"),
            (42.0, "seek 95"),
            (46.0, "layout side"),
            (52.0, "seek 41"),
            (56.0, "layout frame"),
        ]
        .into_iter()
        .map(|(t, a)| (t, a.to_string()))
        .collect()
    } else {
        Vec::new()
    };
    let mut next_action = 0;
    let mut layout = Layout::Frame;

    let mut decode_lat = Samples::default();
    let mut present_cpu = Samples::default(); // published -> Present() returned
    let mut on_screen = Samples::default(); // published -> displayed (DXGI SyncQPCTime)
    let mut due_late = Samples::default(); // due -> published
    let mut arrival_to_screen = Samples::default();
    let mut cpu_pct = Samples::default();
    let mut gpu_dec = Samples::default();
    let mut gpu_3d = Samples::default();
    let mut pending_presents: VecDeque<(u32, i64)> = VecDeque::new();
    let mut last_serial = 0u64;
    let mut presents = 0u64;
    let mut last_stats_ns = now_ns();
    let mut last_cpu = cpu_time();
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
    let mut gpu_counters: Option<(Option<GpuCounter>, Option<GpuCounter>)> = None;
    let start = now_ns();
    let mut sizes_seen: Vec<(u32, u32)> = Vec::new();
    let mut decoders_seen: Vec<String> = Vec::new();
    let mut stats_frame_stats_ok = false;
    let mut dirty = true;

    while !QUIT.load(Ordering::Relaxed) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if QUIT.load(Ordering::Relaxed) { break; }
        let t = (now_ns() - start) as f64 / 1e9;
        if t > seconds { break; }

        // Scripted actions and keys.
        let mut action: Option<String> = None;
        if next_action < script.len() && t >= script[next_action].0 {
            action = Some(script[next_action].1.clone());
            next_action += 1;
        }
        match KEY.swap(0, Ordering::Relaxed) {
            0x31 => action = Some("layout frame".into()),
            0x32 => action = Some("layout top".into()),
            0x33 => action = Some("layout bottom".into()),
            0x34 => action = Some("layout side".into()),
            0x35 => action = Some("layout zoom".into()),
            0x53 => action = Some("seekback".into()),
            0x4D => action = Some(if player.muted() { "unmute".into() } else { "mute".into() }),
            0x1B => QUIT.store(true, Ordering::Relaxed),
            _ => {}
        }
        if let Some(a) = action {
            println!("[{t:5.1} s] {a}");
            let mut it = a.split(' ');
            match (it.next(), it.next()) {
                (Some("layout"), Some(l)) => {
                    layout = match l { "top" => Layout::Top, "bottom" => Layout::Bottom, "side" => Layout::SideBySide, "zoom" => Layout::Zoom, _ => Layout::Frame };
                    dirty = true;
                }
                (Some("seek"), Some(s)) => player.seek(BASE_TS + (s.parse::<f64>().unwrap() * 1000.0) as i64, false),
                (Some("seekback"), _) => player.seek(player.state().position_ms - 10_000, false),
                (Some("mute"), _) => player.set_muted(true),
                (Some("unmute"), _) => player.set_muted(false),
                _ => {}
            }
        }

        // Wait for a new frame (or input, or a 16 ms tick for the zoom animation).
        let wait_ms = if layout == Layout::Zoom { 16 } else { 100 };
        unsafe {
            MsgWaitForMultipleObjectsEx(Some(&[frame_event]), wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        let serial = player.frame_serial();
        if serial == last_serial && !dirty && layout != Layout::Zoom && !RESIZED.load(Ordering::Relaxed) {
            continue;
        }
        if RESIZED.swap(false, Ordering::Relaxed) {
            let (w, h) = client_size(hwnd);
            if (w, h) != (width, height) {
                drop(rtv.take());
                unsafe {
                    gpu.context().OMSetRenderTargets(None, None);
                    swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, sc_flags).unwrap();
                }
                width = w;
                height = h;
                rtv = Some(make_rtv(&swap));
            }
        }
        // The swap chain can take a frame (at most one queued): then pick the newest picture.
        unsafe { WaitForSingleObjectEx(waitable, 100, true) };
        let Some(frame) = player.latest_frame() else { continue };
        let new_frame = serial != last_serial;
        last_serial = player.frame_serial();
        dirty = false;

        let ctx = gpu.context();
        let target = (width, height);
        let area = Rect::new(0.0, 0.0, width as f32, height as f32);
        let (fw, fh) = (frame.width as f32, frame.height as f32);
        unsafe {
            ctx.OMSetRenderTargets(Some(&[rtv.clone()]), None);
            ctx.ClearRenderTargetView(rtv.as_ref().unwrap(), &[0.05, 0.05, 0.07, 1.0]);
        }
        match layout {
            Layout::Frame => renderer.draw(ctx, &frame, Rect::FULL, area.fit(fw, fh), target, None),
            Layout::Top => renderer.draw(ctx, &frame, Rect::TOP, area.fit(fw, fh / 2.0), target, None),
            Layout::Bottom => renderer.draw(ctx, &frame, Rect::BOTTOM, area.fit(fw, fh / 2.0), target, None),
            Layout::SideBySide => {
                let half = width as f32 / 2.0;
                renderer.draw(ctx, &frame, Rect::TOP, Rect::new(0.0, 0.0, half, height as f32).fit(fw, fh / 2.0), target, None);
                renderer.draw(ctx, &frame, Rect::BOTTOM, Rect::new(half, 0.0, width as f32, height as f32).fit(fw, fh / 2.0), target, None);
            }
            Layout::Zoom => {
                // Pan around the top lens at 2.5x.
                let z = 1.0 / 2.5;
                let ph = t as f32 * 0.6;
                let cx = 0.5 + 0.3 * ph.cos();
                let cy = 0.25 + 0.12 * ph.sin();
                let src = Rect::new(cx - z / 2.0, cy - z / 4.0, cx + z / 2.0, cy + z / 4.0);
                let dst = area.fit(fw, fh / 2.0);
                renderer.draw(ctx, &frame, src, dst, target, Some(dst));
            }
        }
        let hr = unsafe { swap.Present(1, DXGI_PRESENT(0)) };
        let after = now_ns();
        presents += 1;
        if hr.is_err() {
            eprintln!("Present failed: {hr:?}");
        }
        if new_frame {
            if frame.decode_done_ns > 0 && frame.decode_start_ns > 0 {
                decode_lat.add((frame.decode_done_ns - frame.decode_start_ns) as f64 / 1e6);
            }
            present_cpu.add((after - frame.published_ns) as f64 / 1e6);
            if let Ok(id) = unsafe { swap.GetLastPresentCount() } {
                pending_presents.push_back((id, frame.published_ns));
                if pending_presents.len() > 64 { pending_presents.pop_front(); }
            }
            if !sizes_seen.contains(&(frame.width, frame.height)) {
                sizes_seen.push((frame.width, frame.height));
                println!("[{t:5.1} s] picture {}x{} ({})", frame.width, frame.height, frame.decoder);
            }
            if !decoders_seen.iter().any(|d| d == frame.decoder) {
                decoders_seen.push(frame.decoder.to_string());
            }
            let _ = &mut arrival_to_screen;
        }
        // When did presented frames reach the screen?
        let mut fs = DXGI_FRAME_STATISTICS::default();
        if unsafe { swap.GetFrameStatistics(&mut fs) }.is_ok() {
            stats_frame_stats_ok = true;
            while let Some(&(id, published)) = pending_presents.front() {
                if id > fs.PresentCount { break; }
                pending_presents.pop_front();
                if id == fs.PresentCount {
                    on_screen.add((qpc_to_ns(fs.SyncQPCTime) - published) as f64 / 1e6);
                }
            }
        }

        // Once a second: stats.
        let now = now_ns();
        if now - last_stats_ns >= 1_000_000_000 {
            let cpu = cpu_time();
            let pct = (cpu - last_cpu) as f64 * 100.0 / ((now - last_stats_ns) as f64 / 100.0) / cores;
            last_cpu = cpu;
            last_stats_ns = now;
            if t > 3.0 { cpu_pct.add(pct); }
            if gpu_counters.is_none() && t > 2.0 {
                gpu_counters = Some((GpuCounter::new("VideoDecode"), GpuCounter::new("3D")));
            }
            let (gd, g3) = match &gpu_counters {
                Some((a, b)) => (a.as_ref().and_then(|c| c.sample()), b.as_ref().and_then(|c| c.sample())),
                None => (None, None),
            };
            if let Some(v) = gd { if t > 3.5 { gpu_dec.add(v); } }
            if let Some(v) = g3 { if t > 3.5 { gpu_3d.add(v); } }
            let st = player.state();
            let ds = player.decoder_stats();
            due_late.add(ds.publish_late_ms);
            let a = st.audio.as_ref();
            println!(
                "[{t:5.1} s] {:?} {}x{} {:.1} fps jitter {} ms dropped {} | dec {:.2} ms (gpu {:.2}) lead {:.1} late {:.2} | screen {:.1} ms | audio q {} lvl {} x{:.2} uf {} rb {} drop {} | cpu {:.1}% gpu dec {} 3d {} | {}",
                st.phase,
                st.width,
                st.height,
                st.fps,
                st.jitter_ms,
                st.dropped,
                ds.decode_ms,
                ds.gpu_decode_ms,
                ds.lead_ms,
                ds.publish_late_ms,
                on_screen.0.last().copied().unwrap_or(f64::NAN),
                a.map(|a| a.queue_ms).unwrap_or(0),
                a.map(|a| a.level_ms).unwrap_or(0),
                a.map(|a| a.speed).unwrap_or(1.0),
                a.map(|a| a.underruns).unwrap_or(0),
                a.map(|a| a.rebuffers).unwrap_or(0),
                a.map(|a| a.dropped).unwrap_or(0),
                pct,
                gd.map(|v| format!("{v:.1}%")).unwrap_or("-".into()),
                g3.map(|v| format!("{v:.1}%")).unwrap_or("-".into()),
                st.seeking_to.map(|s| format!("seeking to +{:.1}", (s - BASE_TS) as f64 / 1000.0)).unwrap_or_default(),
            );
        }
    }

    let st = player.state();
    let ds = player.decoder_stats();
    println!("\n==== summary ({:.0} s, jitter {}, measure {}) ====", (now_ns() - start) as f64 / 1e9, jitter, measure);
    println!("decoders used: {}", decoders_seen.join(", "));
    println!("picture sizes: {}", sizes_seen.iter().map(|(w, h)| format!("{w}x{h}")).collect::<Vec<_>>().join(", "));
    println!("frames in {} out {} dropped {} | presents {} | stalls {} (longest {} ms) | first frame {} ms", ds.frames_in, ds.frames_out, ds.dropped, presents, st.stalls, st.longest_stall_ms, st.first_frame_ms);
    if measure {
        println!("decode latency, submit -> texture ready (ms): {}", decode_lat.summary());
    }
    println!("due -> handed to the UI (ms, 1 s averages): {}", due_late.summary());
    println!("handed to the UI -> Present() returned (ms): {}", present_cpu.summary());
    if stats_frame_stats_ok {
        println!("handed to the UI -> on screen (DXGI vblank, ms): {}", on_screen.summary());
    }
    println!("pacer jitter buffer now: {} ms", st.jitter_ms);
    println!("process CPU, % of all {} logical CPUs: {}", cores, cpu_pct.summary());
    println!("GPU video decode engine use (this process, %): {}", gpu_dec.summary());
    println!("GPU 3D engine use (this process, %): {}", gpu_3d.summary());
    if let Some(a) = st.audio {
        println!("audio: {} {} Hz x{} queue {} ms level {} ms speed {:.2} frames {} dropped {} underruns {} rebuffers {}", a.codec, a.rate, a.channels, a.queue_ms, a.level_ms, a.speed, a.frames, a.dropped, a.underruns, a.rebuffers);
    }
    player.stop();
    drop(rtv);
    unsafe { let _ = DestroyWindow(hwnd); }
}
