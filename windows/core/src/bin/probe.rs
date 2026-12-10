//! Desktop probe for exercising the core against the real HomeBase (mirrors android/core `tools/Probe.kt`).
//!
//! It resumes the session from the Node server's `.eufy-session.json` READ-ONLY (never written back) and only runs
//! read-only operations: device list, connect, live, 24/7 ranges and playback, event lists / pictures / clips,
//! storage info, the face roster, PTZ preset lists / preset pictures / PTZ settings as reported. It never sends PTZ
//! moves or writes, power, rename or settings commands.
//!
//! Usage: eufy-probe <command> …   (EUFY_SESSION overrides the session file; EUFYX_LOG=0 silences the core log)
//!   devices
//!   connect <sn> [times]                 control-session connect time (fresh backend each time)
//!   live <sn> [seconds] [repeat] [lens] [out]   lens: both|wide|ptz|pip|pipptz (S4); out: a file base for the Annex-B video (+ .aac)
//!   ranges <sn> <fromUnix> <toUnix>
//!   playback <sn> <unixSec> [script] [out]   script: w<sec>,s<n>,a0|a1,p,r,k<sec>,h<sec>
//!   events <sn> <yyyy-MM-dd>
//!   thumb <sn> [out.jpg]
//!   evpic <sn> <eventId> [out.jpg]
//!   event <sn> <eventId> [out]
//!   storage <sn>
//!   people <sn>
//!   faces <sn>                           the face roster: counts, path shapes, one picture's size (no names)
//!   evflags <sn> <yyyy-MM-dd>            how many events are favourites / name people
//!   lockstate                            each lock's state and battery from the cloud
//!   autolock <lockSn>                    the lock's auto-lock setting (a settings read over P2P to the lock)
//!   presets <sn>                         the PTZ preset list (read-only query 6034)
//!   presetpic <sn> <id> [out.jpg]        a preset's picture (read-only query 6097)
//!   ptzsettings <sn>                     PTZ settings from the camera's params (and which PTZ params it reports)
//!   settings <sn…> [fresh]               the camera page's settings as read (station table, else cloud copy)
//!   signal <sn>                          the S4's Wi-Fi signal test (read-only 1405)
//!   zones <sn…>                          each camera's activity zones as read (station table, else cloud copy)
//!   auth
//!   push [seconds]                       Google check-in + registration (in memory) + token to eufy + MCS for a while.
//!                                        Point EUFY_SESSION at the Windows app's own sign-in (never another app's).

use std::io::Write;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eufy_core::*;

fn session_store() -> Arc<dyn SessionStore> {
    let path = std::env::var("EUFY_SESSION").unwrap_or_else(|_| "../.eufy-session.json".into()); // the repo root, when run from windows/
    Arc::new(FileSessionStore::new(path, true)) // read-only: the file belongs to the running Node server
}

fn logger(t0: Instant) -> Log {
    let quiet = std::env::var("EUFYX_LOG").map(|v| v == "0").unwrap_or(false);
    Arc::new(move |s: &str| if !quiet { eprintln!("{:>6} ms  {s}", t0.elapsed().as_millis()) })
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

#[derive(Default)]
struct Stats {
    first_frame: Option<u128>,
    first_key: Option<u128>,
    video: u64,
    keyframes: u64,
    audio: u64,
    bytes: u64,
    flushes: u64,
    codec: Option<VideoCodec>,
    audio_codec: Option<AudioCodec>,
    sizes: std::collections::BTreeMap<String, u64>,
    first_ts: i64,
    last_ts: i64,
    arrivals: Vec<Instant>,
    max_gap: u128,
    /// Gaps over 500 ms: (ms since start when the late frame came, gap ms, keyframe).
    long_gaps: Vec<(u128, u128, bool)>,
    max_unit: usize,
    ended: Option<Option<String>>,
    vout: Option<std::io::BufWriter<std::fs::File>>,
    aout: Option<std::io::BufWriter<std::fs::File>>,
    phase_frames: u64,
    phase_first_at: Option<Instant>,
    phase_first_ts: i64,
    phase_last_ts: i64,
    /// Frame size changes: (ms since start, "WxH").
    geometry: Vec<(u128, String)>,
    key_sizes: Vec<usize>,
    /// Bytes / time from 3 s in (past the first keyframes and any switch).
    steady_bytes: u64,
    steady_first: Option<Instant>,
    steady_last: Option<Instant>,
}

struct CaptureSink { t0: Mutex<Instant>, out: Option<String>, st: Mutex<Stats>, done: Condvar }

impl CaptureSink {
    fn new(out: Option<String>) -> Arc<CaptureSink> { Arc::new(CaptureSink { t0: Mutex::new(Instant::now()), out, st: Mutex::new(Stats::default()), done: Condvar::new() }) }

    fn wait_end(&self, timeout: Duration) {
        let g = self.st.lock().unwrap();
        let _ = self.done.wait_timeout_while(g, timeout, |s| s.ended.is_none()).unwrap();
    }

    fn report(&self, what: &str, elapsed: Duration) {
        let mut s = self.st.lock().unwrap();
        if let Some(v) = s.vout.as_mut() { let _ = v.flush(); }
        if let Some(a) = s.aout.as_mut() { let _ = a.flush(); }
        let span = if s.arrivals.len() > 1 { s.arrivals.last().unwrap().duration_since(s.arrivals[0]).as_millis() } else { 0 };
        let fps = if span > 0 { (s.video - 1) as f64 * 1000.0 / span as f64 } else { 0.0 };
        let ts_span = s.last_ts - s.first_ts;
        println!("{what}: elapsed {} ms, first frame {} ms (first keyframe {} ms)", elapsed.as_millis(),
            s.first_frame.map(|v| v as i64).unwrap_or(-1), s.first_key.map(|v| v as i64).unwrap_or(-1));
        println!("  video {} units ({} key), {fps:.1} fps by arrival, recorded span {ts_span} ms ({} fps by stamp), {} KiB, max unit {} KiB, max gap {} ms",
            s.video, s.keyframes, if ts_span > 0 { format!("{:.1}", (s.video - 1) as f64 * 1000.0 / ts_span as f64) } else { "-".into() }, s.bytes / 1024, s.max_unit / 1024, s.max_gap);
        if !s.long_gaps.is_empty() { println!("  gaps over 500 ms (at ms, gap ms, ended by a keyframe): {:?}", s.long_gaps); }
        println!("  codec {:?} sizes {:?} audio {} ({:?}) flushes {}; first stamp {} (now-{} ms)", s.codec, s.sizes, s.audio, s.audio_codec, s.flushes, s.first_ts,
            chrono::Utc::now().timestamp_millis() - s.first_ts);
        let steady_ms = match (s.steady_first, s.steady_last) { (Some(a), Some(b)) => b.duration_since(a).as_millis().max(1), _ => 0 };
        let total_ms = if span > 0 { span } else { 1 };
        println!("  geometry {:?}; keyframes KiB {:?}; {} kbit/s overall, steady (from 3 s) {} kbit/s",
            s.geometry, s.key_sizes.iter().take(10).map(|b| b / 1024).collect::<Vec<_>>(), s.bytes * 8 / total_ms as u64,
            if steady_ms > 0 { (s.steady_bytes * 8 / steady_ms as u64).to_string() } else { "-".into() });
        println!("  end: {}", match &s.ended { Some(Some(e)) => format!("error {e}"), Some(None) => "normal".into(), None => "still open".into() });
    }

    fn end_phase(&self, name: &str, start: Instant, t: i64) {
        let mut s = self.st.lock().unwrap();
        let rate = match s.phase_first_at { Some(at) if s.phase_last_ts > s.phase_first_ts => (s.phase_last_ts - s.phase_first_ts) as f64 / at.elapsed().as_millis().max(1) as f64, _ => 0.0 };
        println!("  [{name}] {} ms: {} frames, first after {} ms at {} s, recorded {} ms â†’ {rate:.2}Ã— real time", start.elapsed().as_millis(), s.phase_frames,
            s.phase_first_at.map(|a| a.duration_since(start).as_millis() as i64).unwrap_or(-1),
            if s.phase_first_ts > 0 { s.phase_first_ts / 1000 - t } else { -1 }, s.phase_last_ts - s.phase_first_ts);
        s.phase_frames = 0;
        s.phase_first_at = None;
    }
}

impl MediaSink for CaptureSink {
    fn on_video(&self, codec: VideoCodec, keyframe: bool, ts: i64, w: u32, h: u32, data: Vec<u8>) {
        let now = Instant::now();
        let t0 = *self.t0.lock().unwrap();
        let mut s = self.st.lock().unwrap();
        if s.video == 0 { s.first_frame = Some(now.duration_since(t0).as_millis()); }
        if keyframe && s.keyframes == 0 { s.first_key = Some(now.duration_since(t0).as_millis()); }
        if let Some(l) = s.arrivals.last() {
            let g = now.duration_since(*l).as_millis();
            s.max_gap = s.max_gap.max(g);
            if g > 500 { let at = now.duration_since(t0).as_millis(); s.long_gaps.push((at, g, keyframe)); }
        }
        s.video += 1;
        if keyframe { s.keyframes += 1; }
        s.bytes += data.len() as u64;
        s.max_unit = s.max_unit.max(data.len());
        s.codec = Some(codec);
        *s.sizes.entry(format!("{w}x{h}")).or_insert(0) += 1;
        let g = format!("{w}x{h}");
        if s.geometry.last().map(|x| x.1 != g).unwrap_or(true) { s.geometry.push((now.duration_since(t0).as_millis(), g)); }
        if keyframe { s.key_sizes.push(data.len()); }
        if now.duration_since(t0) >= Duration::from_secs(3) {
            if s.steady_first.is_none() { s.steady_first = Some(now); } else { s.steady_bytes += data.len() as u64; }
            s.steady_last = Some(now);
        }
        if s.first_ts == 0 { s.first_ts = ts; }
        s.last_ts = ts;
        s.arrivals.push(now);
        if s.phase_frames == 0 { s.phase_first_ts = ts; s.phase_first_at = Some(now); }
        s.phase_frames += 1;
        s.phase_last_ts = ts;
        if let Some(base) = &self.out {
            if s.vout.is_none() {
                let ext = if codec == VideoCodec::H265 { "h265" } else { "h264" };
                s.vout = std::fs::File::create(format!("{base}.{ext}")).ok().map(|f| std::io::BufWriter::with_capacity(1 << 20, f));
            }
            if let Some(v) = s.vout.as_mut() { let _ = v.write_all(&data); }
        }
    }
    fn on_audio(&self, _ts: i64, data: Vec<u8>, codec: AudioCodec) {
        let mut s = self.st.lock().unwrap();
        s.audio += 1;
        s.audio_codec = Some(codec);
        if let (Some(base), AudioCodec::AacLc) = (&self.out, codec) {
            if s.aout.is_none() { s.aout = std::fs::File::create(format!("{base}.aac")).ok().map(std::io::BufWriter::new); }
            if let Some(a) = s.aout.as_mut() { let _ = a.write_all(&data); }
        }
    }
    fn on_flush(&self) { self.st.lock().unwrap().flushes += 1; }
    fn on_end(&self, error: Option<String>) {
        self.st.lock().unwrap().ended = Some(error);
        self.done.notify_all();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // (Serials masked in the echo.)
    let shown: Vec<String> = args.iter().map(|a| if a.len() == 16 && a.starts_with('T') && a.chars().all(|c| c.is_ascii_alphanumeric()) { format!("{}…{}", &a[..5], &a[12..]) } else { a.clone() }).collect();
    println!("eufyx core probe: {}", shown.join(" "));
    let t0 = Instant::now();
    let log = logger(t0);
    let arg = |i: usize| args.get(i).cloned();
    let need = |i: usize, what: &str| -> String { args.get(i).cloned().unwrap_or_else(|| { eprintln!("missing {what}"); std::process::exit(2) }) };
    let cmd = arg(0).unwrap_or_default();
    let backend = || Backend::new(session_store(), Some(Arc::new(MemorySessionStore::default())), log.clone());
    match cmd.as_str() {
        "auth" => {
            let a = Auth::new(session_store(), log.clone());
            let st = block(a.resume());
            println!("resume: {}", match st { AuthState::SignedIn { .. } => "signed in", AuthState::SignedOut => "signed out", _ => "other" });
        }
        "devices" => {
            let b = backend();
            let t = Instant::now();
            let list = block(b.devices(true));
            match list {
                Ok(list) => {
                    println!("{} devices in {} ms; house clock: today {} (zone {:?})", list.len(), t.elapsed().as_millis(), home_time::today_string(), home_time::zone());
                    for d in list {
                        println!("{} {:?} {} {:?} station=…{} ch={:?} state={:?} battery={:?} rssi={:?} nightVision={:?} enabled={:?} ptz={} power={} props={}",
                            d.sn, d.name, d.model, d.kind, d.station_sn.as_deref().map(|s| &s[s.len().saturating_sub(4)..]).unwrap_or(""), d.channel, d.state(), d.battery(), d.wifi_rssi(),
                            d.props.get("nightVision"), d.props.get("enabled"), d.has_ptz(), d.can_switch_power(), d.props.len());
                    }
                }
                Err(e) => println!("devices failed: {e}"),
            }
        }
        "connect" => {
            let sn = need(1, "sn");
            let times: usize = arg(2).and_then(|v| v.parse().ok()).unwrap_or(3);
            let keys: Arc<dyn SessionStore> = Arc::new(MemorySessionStore::default());
            // EUFY_PROBE_STALE_CIPHER=<id>: start with a wrong (random) key kept for that cipher, as if eufy had rotated it.
            if let Ok(id) = std::env::var("EUFY_PROBE_STALE_CIPHER") {
                let junk: String = (0..32).map(|i| format!("{:02x}", (i * 37 + 11) as u8)).collect();
                keys.save(&format!("{{\"_ciphers\":{{\"{id}\":{{\"ecc\":\"{junk}\"}}}}}}"));
            }
            for i in 1..=times {
                let b = Backend::new(session_store(), Some(keys.clone()), log.clone());
                if let Err(e) = block(b.devices(false)) { println!("devices failed: {e}"); return; }
                if i == 1 { println!("HomeBase LAN address from the cloud: {:?}", block(b.probe_lan_ip(&sn)).ok().flatten()); }
                match block(b.probe_connect(&sn)) {
                    Ok((path, ms, l2)) => println!("connect #{i}: {ms} ms, path {path:?}, level-2 {l2} (cipher key {})", if i == 1 { "from the cloud" } else { "kept from run #1" }),
                    Err(e) => println!("connect #{i} failed: {e}"),
                }
                let stats = b.link_stats(&sn);
                println!("  link: {:?}", stats.map(|s| (s.route, s.rtt_ms, s.sessions)));
                b.close();
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        "live" => {
            let sn = need(1, "sn");
            // After the sn: numbers are seconds then repeat, a lens id is the lens, anything else the output base.
            let rest: Vec<String> = args.iter().skip(2).cloned().collect();
            let nums: Vec<u64> = rest.iter().filter_map(|v| v.parse().ok()).collect();
            let secs: u64 = nums.first().copied().unwrap_or(10);
            let repeat: usize = nums.get(1).copied().unwrap_or(1) as usize;
            let lens = rest.iter().find(|v| Lens::ALL.iter().any(|l| l.id() == v.as_str())).map(|v| Lens::from_id(v)).unwrap_or_default();
            let out = rest.iter().find(|v| v.parse::<u64>().is_err() && !Lens::ALL.iter().any(|l| l.id() == v.as_str())).cloned();
            println!("lens {}", lens.id());
            let b = backend();
            if let Err(e) = block(b.devices(false)) { println!("devices failed: {e}"); return; }
            for i in 1..=repeat {
                let sink = CaptureSink::new(if i == 1 { out.clone() } else { None });
                let t = Instant::now();
                *sink.t0.lock().unwrap() = t;
                let h = b.live(&sn, sink.clone(), true, lens);
                std::thread::sleep(Duration::from_secs(secs));
                h.close();
                std::thread::sleep(Duration::from_millis(800));
                sink.report(&format!("live #{i}"), t.elapsed());
                println!("  route {:?}, sessions {:?}", b.route(&sn), b.sessions(&sn).iter().map(|s| (s.label.clone(), s.path.clone(), s.rtt_ms)).collect::<Vec<_>>());
            }
            b.close();
        }
        "ranges" => {
            let sn = need(1, "sn");
            let from: i64 = need(2, "from").parse().unwrap();
            let to: i64 = need(3, "to").parse().unwrap();
            let b = backend();
            let _ = block(b.devices(false));
            let t = Instant::now();
            match block(b.continuous_ranges(&sn, from, to)) {
                Ok(r) => println!("{} ranges in {} ms: {}", r.len(), t.elapsed().as_millis(), r.iter().map(|x| format!("{}-{}", x.start_sec, x.end_sec)).collect::<Vec<_>>().join(", ")),
                Err(e) => println!("ranges failed after {} ms: {e}", t.elapsed().as_millis()),
            }
            b.close();
        }
        "playback" => {
            let sn = need(1, "sn");
            let t: i64 = need(2, "unixSec").parse().unwrap();
            let script = arg(3).unwrap_or_else(|| "w8".into());
            let out = arg(4);
            let b = backend();
            let _ = block(b.devices(false));
            let sink = CaptureSink::new(out);
            let start = Instant::now();
            *sink.t0.lock().unwrap() = start;
            let h = b.playback(&sn, t, sink.clone(), 1, true);
            let mut name = "start".to_string();
            let mut phase = Instant::now();
            for step in script.split(',') {
                let (c, a) = step.split_at(1);
                match c {
                    "w" => { std::thread::sleep(Duration::from_secs_f64(a.parse().unwrap_or(1.0))); sink.end_phase(&name, phase, t); phase = Instant::now(); name = format!("after {step}"); }
                    "s" => { h.set_speed(a.parse().unwrap_or(1)); name = format!("speed {a}"); }
                    "a" => { h.set_audio(a == "1"); name = format!("audio {a}"); }
                    "p" => { h.pause(); name = "paused".into(); }
                    "r" => { h.resume(); name = "resumed".into(); }
                    "k" => { h.seek((t + a.parse::<i64>().unwrap_or(0)) * 1000, false); name = format!("seek +{a}"); }
                    "h" => { h.seek((t + a.parse::<i64>().unwrap_or(0)) * 1000, true); name = format!("hold +{a}"); }
                    _ => {}
                }
            }
            h.close();
            std::thread::sleep(Duration::from_millis(500));
            sink.report("playback", start.elapsed());
            b.close();
        }
        "events" => {
            let sn = need(1, "sn");
            let day = need(2, "day");
            let b = backend();
            let _ = block(b.devices(false));
            for pass in ["cold", "cached", "fresh"] {
                let t = Instant::now();
                match block(b.events(&sn, &day, pass == "fresh")) {
                    Ok(ev) => {
                        println!("{pass}: {} events in {} ms", ev.len(), t.elapsed().as_millis());
                        if pass == "cold" { for e in &ev { println!("  {} {} â†’ {} {}-{} {:?}", e.id, e.start, &e.end[e.end.len().saturating_sub(8)..], e.start_sec, e.end_sec, e.types); } }
                    }
                    Err(e) => println!("{pass}: events failed after {} ms: {e}", t.elapsed().as_millis()),
                }
            }
            b.close();
        }
        "thumb" | "evpic" => {
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            let (id, out) = if cmd == "evpic" { (Some(need(2, "eventId")), arg(3)) } else { (None, arg(2)) };
            for pass in ["first", "again"] {
                let t = Instant::now();
                let r = match &id { Some(id) => block(b.event_picture(&sn, id)), None => block(b.latest_picture(&sn)) };
                match r {
                    Ok(Some(p)) => {
                        println!("{pass}: picture {} bytes, taken {:?}, {} ms, jpeg={}", p.jpeg.len(), p.taken_at, t.elapsed().as_millis(), p.jpeg.starts_with(&[0xFF, 0xD8]));
                        if pass == "first" { if let Some(o) = &out { let _ = std::fs::write(o, &p.jpeg); } }
                    }
                    Ok(None) => println!("{pass}: no picture ({} ms)", t.elapsed().as_millis()),
                    Err(e) => println!("{pass}: picture failed after {} ms: {e}", t.elapsed().as_millis()),
                }
            }
            b.close();
        }
        "event" => {
            let sn = need(1, "sn");
            let id = need(2, "eventId");
            let out = arg(3);
            let b = backend();
            let _ = block(b.devices(false));
            let sink = CaptureSink::new(out);
            let t = Instant::now();
            *sink.t0.lock().unwrap() = t;
            let h = b.event_playback(&sn, &id, sink.clone());
            sink.wait_end(Duration::from_secs(120));
            let took = t.elapsed();
            h.close();
            sink.report("event", took);
            b.close();
        }
        "storage" => {
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            let t = Instant::now();
            match block(b.storage_info(&sn, true)) {
                Ok(Some(s)) => {
                    println!("storage in {} ms:", t.elapsed().as_millis());
                    for d in s.disks { println!("  {} total {:?} MB, video {:?}, free {:?}, system {:?}, health {:?}, model {:?}", d.kind, d.total_mb, d.video_mb, d.free_mb, d.system_mb, d.health, d.model); }
                }
                Ok(None) => println!("no storage info"),
                Err(e) => println!("storage failed after {} ms: {e}", t.elapsed().as_millis()),
            }
            b.close();
        }
        "people" => {
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            let t = Instant::now();
            match block(b.people(&sn)) {
                Ok(p) => println!("{} people in {} ms ({} named, {} strangers)", p.len(), t.elapsed().as_millis(),
                    p.values().filter(|n| !n.to_lowercase().starts_with("stranger")).count(), p.values().filter(|n| n.to_lowercase().starts_with("stranger")).count()),
                Err(e) => println!("people failed: {e}"),
            }
            b.close();
        }
        "faces" => {
            // Counts and path shapes only: never names, never pictures on disk.
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            let t = Instant::now();
            match block(b.faces(&sn, true)) {
                Ok(list) => {
                    let named = list.iter().filter(|p| !p.is_stranger()).count();
                    println!("{} people in {} ms: {} named, {} unnamed, {} with a picture", list.len(), t.elapsed().as_millis(), named, list.len() - named, list.iter().filter(|p| p.has_picture).count());
                    for p in list.iter().take(5) { println!("  id {} named={} faces={} last_seen={:?} picture={}", p.id, !p.is_stranger(), p.faces, p.last_seen, p.has_picture); }
                    if let Ok(paths) = block(b.probe_face_paths(&sn, 3)) { for p in paths { println!("  path shape: {p}"); } }
                    if let Some(p) = list.iter().find(|p| p.has_picture) {
                        let t = Instant::now();
                        match block(b.face_picture(&sn, &p.id)) {
                            Ok(Some(pic)) => println!("  one face picture: {} bytes in {} ms, jpeg={}", pic.jpeg.len(), t.elapsed().as_millis(), pic.jpeg.starts_with(&[0xFF, 0xD8])),
                            Ok(None) => println!("  no face picture"),
                            Err(e) => println!("  face picture failed after {} ms: {e}", t.elapsed().as_millis()),
                        }
                    }
                }
                Err(e) => println!("faces failed: {e}"),
            }
            b.close();
        }
        "evflags" => {
            let (sn, day) = (need(1, "sn"), need(2, "day"));
            let b = backend();
            let _ = block(b.devices(false));
            match block(b.events(&sn, &day, true)) {
                Ok(list) => println!("{} events: {} favourites, {} with recognised people", list.len(), list.iter().filter(|e| e.favorite).count(), list.iter().filter(|e| !e.person_ids.is_empty()).count()),
                Err(e) => println!("events failed: {e}"),
            }
            b.close();
        }
        "lockstate" => {
            let b = backend();
            for d in block(b.devices(true)).unwrap_or_default().into_iter().filter(|d| d.kind == DeviceKind::Lock) {
                println!("lock …{}: state {:?} (raw {:?}) battery {:?}", &d.sn[d.sn.len().saturating_sub(4)..], d.lock_state(), d.props.get("lockState"), d.battery());
            }
            b.close();
        }
        "autolock" => {
            // A read: the lock's settings (GET_SETTINGS) over a short P2P session to the lock.
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            let t = Instant::now();
            match block(b.auto_lock(&sn)) {
                Ok(a) => println!("auto-lock {:?} in {} ms", a, t.elapsed().as_millis()),
                Err(e) => println!("auto-lock read failed after {} ms: {e}", t.elapsed().as_millis()),
            }
            b.close();
        }
        "presets" => {
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            let t = Instant::now();
            match block(b.ptz_preset_list(&sn)) {
                Ok(list) => {
                    println!("{} presets in {} ms", list.len(), t.elapsed().as_millis());
                    for p in list { println!("  #{} enabled={} home={} zoom={}", p.id + 1, p.enabled, p.is_default, p.zoom); }
                }
                Err(e) => println!("presets failed: {e}"),
            }
            b.close();
        }
        "presetpic" => {
            let sn = need(1, "sn");
            let id: i32 = need(2, "id").parse().unwrap_or(0);
            let out = arg(3);
            let b = backend();
            let _ = block(b.devices(false));
            let t = Instant::now();
            match block(b.preset_picture(&sn, id)) {
                Ok(Some(p)) => {
                    println!("preset #{} picture {} bytes in {} ms, jpeg={}", id + 1, p.jpeg.len(), t.elapsed().as_millis(), p.jpeg.starts_with(&[0xFF, 0xD8]));
                    if let Some(o) = out { let _ = std::fs::write(o, &p.jpeg); }
                }
                Ok(None) => println!("no picture ({} ms)", t.elapsed().as_millis()),
                Err(e) => println!("picture failed after {} ms: {e}", t.elapsed().as_millis()),
            }
            b.close();
        }
        "ptzsettings" => {
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            println!("{:?}", block(b.ptz_settings(&sn)));
            if let Ok(Some(d)) = block(b.device_details(&sn)) {
                println!("  params 6000-6599 reported: {:?}", d.params.iter().map(|p| p.id).filter(|i| (6000..6600).contains(i)).collect::<Vec<_>>());
                for p in d.params.iter().filter(|p| [6015, 6016, 6017, 6031, 6037, 6093, 6094, 6099, 6210, 6211, 6212, 6242, 6474].contains(&p.id)) {
                    println!("  param {} = {:?}", p.id, p.value.chars().take(60).collect::<String>());
                }
            }
            b.close();
        }
        "settings" => {
            // Read-only: what the camera page shows (station table, else cloud copy), and a fresh table on demand.
            let b = backend();
            let _ = block(b.devices(false));
            for sn in args.iter().skip(1).filter(|a| *a != "fresh") {
                let masked = format!("{}…{}", &sn[..5.min(sn.len())], &sn[sn.len().saturating_sub(2)..]);
                match block(b.camera_settings(sn, args.iter().any(|a| a == "fresh"))) {
                    Ok(Some(s)) => {
                        println!("{masked}: from {}, snooze {:?}, can snooze {}, signal test {}", if s.from_station { "the station table" } else { "the cloud copy" }, s.snooze, s.can_snooze, s.signal_test);
                        for x in &s.settings { println!("   [{}] {} = {:?}", x.group, x.key, x.value); }
                    }
                    Ok(None) => println!("{masked}: no settings page"),
                    Err(e) => println!("{masked}: {e}"),
                }
            }
            b.close();
        }
        "zones" => {
            // Read-only: each camera's activity zones as the backend reads them.
            let b = backend();
            let _ = block(b.devices(false));
            for sn in args.iter().skip(1) {
                let masked = format!("{}…{}", &sn[..5.min(sn.len())], &sn[sn.len().saturating_sub(2)..]);
                match block(b.activity_zones(sn, false)) {
                    Ok(Some(z)) => {
                        println!("{masked}: max {}, per position {}, from {}", z.max_zones, z.per_position, if z.from_station { "the station table" } else { "the cloud copy" });
                        for l in &z.lists {
                            let zones = l.zones.iter().map(|zone| zone.points.iter().map(|p| format!("({:.3},{:.3})", p.x, p.y)).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("  ");
                            println!("  {}: {}", l.key(), if zones.is_empty() { "none (the whole picture)".to_string() } else { zones });
                        }
                    }
                    Ok(None) => println!("{masked}: no zones offered"),
                    Err(e) => println!("{masked}: {e}"),
                }
            }
            b.close();
        }
        "diag" => {
            // Read-only diagnostics the eufy app itself uses (see diag.rs).
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            match block(b.diagnostics(&sn)) {
                Ok(list) => for (label, lines) in list { println!("== {label}"); for l in lines { println!("  {l}"); } },
                Err(e) => println!("diagnostics failed: {e}"),
            }
            b.close();
        }
        "signal" => {
            // The S4's Wi-Fi signal test (read-only 1405).
            let sn = need(1, "sn");
            let b = backend();
            let _ = block(b.devices(false));
            let r = block(b.wifi_signal_test(&sn, |v| println!("first answer: {v} dBm")));
            println!("measured: {r:?}");
            b.close();
        }
        "push" => {
            // Event pushes: Google check-in + registration (kept only in memory), the token to eufy under the session
            // given (EUFY_SESSION: use the Windows app's own sign-in, never another app's), then the MCS connection
            // for [seconds]. Prints states and events (serials masked); the token is never printed.
            struct H;
            impl push::PushHandler for H {
                fn state(&self, s: push::PushState) { println!("push state: {s:?}"); }
                fn wanted(&self, _: &push::PushEvent, _: Option<&push::PushDevice>) -> bool { true }
                fn event(&self, e: push::PushEvent, d: Option<push::PushDevice>, pic: Option<Vec<u8>>) {
                    println!("push event: {} code {:?} from {} picture {:?} bytes", e.kind, e.code, push::mask_serials(e.device_sn.as_deref().unwrap_or("?")), pic.map(|p| p.len()));
                    let _ = d;
                }
            }
            let secs: u64 = arg(1).and_then(|s| s.parse().ok()).unwrap_or(60);
            let creds: Arc<dyn SessionStore> = Arc::new(MemorySessionStore::default());
            let mut p = push::PushService::start(session_store(), creds.clone(), log.clone(), Arc::new(H));
            std::thread::sleep(Duration::from_secs(secs));
            p.stop();
            println!("registration kept in memory only: {}", creds.load().map(|t| t.len()).unwrap_or(0) > 0);
        }
        _ => println!("commands: devices | connect <sn> [times] | live <sn> [secs] [repeat] [lens] [out] | ranges <sn> <from> <to> | playback <sn> <unixSec> [script] [out] | events <sn> <yyyy-MM-dd> | thumb <sn> [out.jpg] | evpic <sn> <id> [out.jpg] | event <sn> <id> [out] | storage <sn> | people <sn> | presets <sn> | presetpic <sn> <id> [out.jpg] | ptzsettings <sn> | settings <sn…> [fresh] | signal <sn> | zones <sn…> | auth"),
    }
}
