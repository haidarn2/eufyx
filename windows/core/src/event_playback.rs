//! One event recording downloaded from the HomeBase and delivered as frames with their recorded epoch-ms stamps, as
//! fast as they arrive (the app paces them). Kotlin `EventPlayback.kt` (SDK `receiveRecording`).
//!
//! Wire: CMD_DOWNLOAD_VIDEO (1024) as a level-1 string pair `(path, account id)` on the camera's channel. Frames come
//! back as 1300/1301 on that channel with data type 3 (clear Annex-B / ADTS after the usual headers); 1304 (on the
//! channel or 255) ends it; a 1024 answer with code −111 means the station holds no such file.
//!
//! Measured on a HomeBase 3: the first frame comes 0.33–0.45 s after asking, a 20 s clip is across in 0.2–1.1 s, and
//! the finish frame follows the last media frame by exactly 2.0 s. The row's `frame_num` is the number of video
//! frames, so a transfer is complete once nearly that many have come and it has gone quiet (200 ms on the LAN),
//! without waiting those 2 s; the late finish frame is then swallowed. CMD_DOWNLOAD_CANCEL (1051) stops a transfer
//! within ~40 ms when the app backs out.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::api::{AudioCodec, Error, MediaSink, StreamHandle};
use crate::backend::Core;
use crate::bytes::{i32le, now_ms, tail4};
use crate::json as j;
use crate::media::{self, AccessUnitAssembler, ParamKeeper};
use crate::p2p::{P2PFrame, P2PSession};
use crate::station_db;
use crate::wire::{self, cmd};

const CHUNK: usize = 400_000;
const MISSING: i32 = -111;
const FIRST_FRAME_WAIT_MS: i64 = 20_000;
const IDLE_END_MS: i64 = 15_000;
const CANCEL_QUIET_MS: i64 = 150;
const CANCEL_MAX_MS: i64 = 1_500;
const CANCEL_UNSTARTED_MS: i64 = 700;
const EARLY_SLACK_FRAMES: usize = 2;
const EARLY_QUIET_LAN_MS: i64 = 200;
const EARLY_QUIET_REMOTE_MS: i64 = 600;
/// The finish frame of a transfer ended early still comes, 2.0 s after its last media frame.
const LATE_FINISH_MS: i64 = 2_600;

/// Finish frames still on their way from transfers ended early, per session (as the time until which one is expected).
fn late_finishes() -> &'static Mutex<Vec<(usize, VecDeque<i64>)>> {
    static L: OnceLock<Mutex<Vec<(usize, VecDeque<i64>)>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

fn session_key(s: &Arc<P2PSession>) -> usize { Arc::as_ptr(s) as usize }

fn expect_late_finish(s: &Arc<P2PSession>, until: i64) {
    let mut l = late_finishes().lock().unwrap();
    let k = session_key(s);
    l.retain(|(_, q)| q.back().map(|t| *t > now_ms()).unwrap_or(false));
    match l.iter_mut().find(|(x, _)| *x == k) { Some((_, q)) => q.push_back(until), None => l.push((k, VecDeque::from([until]))) }
}

/// True when this finish frame belongs to an earlier transfer (and is thereby accounted for).
fn is_late_finish(s: &Arc<P2PSession>) -> bool {
    let mut l = late_finishes().lock().unwrap();
    let k = session_key(s);
    let Some((_, q)) = l.iter_mut().find(|(x, _)| *x == k) else { return false };
    let now = now_ms();
    while q.front().map(|t| *t < now).unwrap_or(false) { q.pop_front(); }
    q.pop_front().is_some()
}

pub(crate) struct EventHandle { closed: Arc<AtomicBool> }

impl StreamHandle for EventHandle {
    fn close(&self) { self.closed.store(true, Ordering::Release); }
}
impl Drop for EventHandle { fn drop(&mut self) { self.close(); } }

pub(crate) fn open(core: &Arc<Core>, sn: &str, event_id: &str, sink: Arc<dyn MediaSink>) -> Box<dyn StreamHandle> {
    let closed = Arc::new(AtomicBool::new(false));
    let (core2, sn, id, c2) = (core.clone(), sn.to_string(), event_id.to_string(), closed.clone());
    core.rt.spawn(async move {
        let r = async {
            if !(10..=16).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit()) { return Err(Error::Other("bad recording id".into())); }
            let row = station_db::record_row(&core2, &sn, &id).await?.ok_or_else(|| Error::Other(format!("recording {id} not found")))?;
            let path = j::s(row.get("storage_path")).filter(|p| j::sr(row.get("device_sn")) == Some(sn.as_str()) && station_db::path_ok(p))
                .ok_or_else(|| Error::Other(format!("recording {id} not found")))?;
            let frame_num = j::i(row.get("frame_num")).unwrap_or(0).max(0) as usize;
            let channel = core2.camera_channel(&sn).await?;
            let station_sn = core2.info(&sn).await?.station_sn;
            core2.db.queued(&station_sn, async {
                if c2.load(Ordering::Acquire) { return Ok(()); } // backed out while waiting in the queue
                let session = core2.control_session(&sn).await?;
                download(&core2, &session, channel, &path, frame_num, sink.clone(), c2.clone()).await
            }).await
        }.await;
        if let Err(e) = r { if !c2.load(Ordering::Acquire) { sink.on_end(Some(e.to_string())); } }
    });
    Box::new(EventHandle { closed })
}

struct Rx { assembler: AccessUnitAssembler, params: ParamKeeper, last_ts: i64, audio: usize }

async fn download(core: &Arc<Core>, session: &Arc<P2PSession>, channel: u8, path: &str, frame_num: usize, sink: Arc<dyn MediaSink>, closed: Arc<AtomicBool>) -> Result<(), Error> {
    let t0 = now_ms();
    let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel::<Option<String>>();
    let received = Arc::new(AtomicBool::new(false));
    let last_frame = Arc::new(AtomicI64::new(t0));
    let units = Arc::new(AtomicUsize::new(0));
    let rx_state = Arc::new(Mutex::new(Rx { assembler: AccessUnitAssembler::new(&[CHUNK]), params: ParamKeeper::default(), last_ts: 0, audio: 0 }));
    let finished = Arc::new(AtomicBool::new(false));
    let listener = {
        let (received, last_frame, units, rx_state, closed, sink, finished, sess) = (received.clone(), last_frame.clone(), units.clone(), rx_state.clone(), closed.clone(), sink.clone(), finished.clone(), Arc::downgrade(session));
        session.add_frame_listener(Arc::new(move |f: &P2PFrame| {
            if finished.load(Ordering::Acquire) { return; }
            match f.command_id {
                cmd::DOWNLOAD_VIDEO => if f.channel == channel && f.data_type == 0 && !received.load(Ordering::Relaxed) && f.data.len() >= 4 && i32le(&f.data, 0) == MISSING {
                    let _ = done_tx.send(Some("the station holds no recording at that path".into()));
                },
                cmd::DOWNLOAD_FINISH => if f.channel == channel || f.channel == 255 {
                    if let Some(s) = sess.upgrade() { if !is_late_finish(&s) { let _ = done_tx.send(None); } }
                },
                cmd::VIDEO_FRAME | cmd::AUDIO_FRAME => {
                    if f.channel != channel || f.data_type != wire::DT_BINARY { return; }
                    received.store(true, Ordering::Relaxed);
                    last_frame.store(now_ms(), Ordering::Relaxed);
                    if closed.load(Ordering::Acquire) { return; }
                    let raw = f.raw();
                    let out = {
                        let mut st = rx_state.lock().unwrap();
                        if f.command_id == cmd::VIDEO_FRAME {
                            let (u, _) = st.assembler.push(raw, media::clear_body);
                            match u {
                                None => None,
                                Some(u) => {
                                    let data = if u.keyframe { st.params.keyframe(u.data) } else if st.params.params.is_none() { return } else { u.data };
                                    st.last_ts = u.stamp48;
                                    units.fetch_add(1, Ordering::Relaxed);
                                    Some((true, st.params.codec(), u.keyframe, u.stamp48, u.width, u.height, data))
                                }
                            }
                        } else if raw.len() > media::audio::HEADER && raw[5] == 0 && st.last_ts > 0 {
                            st.audio += 1;
                            Some((false, st.params.codec(), false, st.last_ts, 0, 0, raw[media::audio::HEADER..].to_vec()))
                        } else { None }
                    };
                    match out {
                        Some((true, c, k, ts, w, h, d)) => sink.on_video(c, k, ts, w.max(0) as u32, h.max(0) as u32, d),
                        Some((false, _, _, ts, _, _, d)) => sink.on_audio(ts, d, AudioCodec::AacLc),
                        None => {}
                    }
                }
                _ => {}
            }
        }))
    };
    session.send_string_pair(cmd::DOWNLOAD_VIDEO, path, &session.admin_user_id, channel);
    let early_quiet = if session.path() == Some("LAN") { EARLY_QUIET_LAN_MS } else { EARLY_QUIET_REMOTE_MS };
    let mut ended_by = "finish frame";
    let err: Option<String> = loop {
        match tokio::time::timeout(Duration::from_millis(40), done_rx.recv()).await {
            Ok(Some(e)) => break e,
            Ok(None) => break Some("download listener gone".into()),
            Err(_) => {}
        }
        // Closed (backed out, another clip): cancel the transfer and let it go quiet.
        if closed.load(Ordering::Acquire) {
            if session.is_connected() { cancel(session, channel, &received, &last_frame).await; }
            ended_by = "cancelled";
            break None;
        }
        let now = now_ms();
        let got = received.load(Ordering::Relaxed);
        let last = last_frame.load(Ordering::Relaxed);
        // Every frame the row counts is here and the station has gone quiet: don't wait for its finish frame.
        if got && frame_num > EARLY_SLACK_FRAMES && units.load(Ordering::Relaxed) >= frame_num - EARLY_SLACK_FRAMES && now - last >= early_quiet {
            expect_late_finish(session, last + LATE_FINISH_MS);
            ended_by = "frame count";
            break None;
        }
        if !got && now - t0 > FIRST_FRAME_WAIT_MS { break Some(format!("the station sent nothing within {FIRST_FRAME_WAIT_MS} ms")); }
        if got && now - last > IDLE_END_MS { break Some("the recording transfer went quiet before its finish frame".into()); }
        if !session.is_connected() { break Some("P2P session lost".into()); }
    };
    finished.store(true, Ordering::Release);
    drop(listener);
    let audio = rx_state.lock().unwrap().audio;
    (core.log)(&format!("[event {}] {}: {} video (the row says {frame_num}), {audio} audio in {} ms, ended by {ended_by}{}",
        tail4(&session.station_sn), path.rsplit('/').next().unwrap_or(""), units.load(Ordering::Relaxed), now_ms() - t0, err.as_ref().map(|e| format!(", {e}")).unwrap_or_default()));
    if !closed.load(Ordering::Acquire) { sink.on_end(err); }
    Ok(())
}

/// Stop the transfer under way: CMD_DOWNLOAD_CANCEL as an int + account id on the camera's channel (the eufy app's
/// `stop_download_event_stream`). Returns once the channel has been quiet for [`CANCEL_QUIET_MS`]. Asked before the
/// first frame, the station may still be opening the file: if frames start after all, it is cancelled once more.
async fn cancel(session: &Arc<P2PSession>, channel: u8, received: &AtomicBool, last_frame: &AtomicI64) {
    let send = || session.send_int_string(cmd::DOWNLOAD_CANCEL, channel as i32, 0, &session.admin_user_id, channel, 1);
    let started_before = received.load(Ordering::Relaxed);
    send();
    let mut sent_at = now_ms();
    let since = sent_at;
    let mut again = false;
    while session.is_connected() {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let now = now_ms();
        if now - since > CANCEL_MAX_MS { break; }
        if !received.load(Ordering::Relaxed) {
            if now - since >= if started_before { CANCEL_QUIET_MS } else { CANCEL_UNSTARTED_MS } { break; }
            continue;
        }
        let last = last_frame.load(Ordering::Relaxed);
        if last > sent_at + 100 && !again { again = true; send(); sent_at = now; continue; } // still coming: once more
        if now - last.max(sent_at) >= CANCEL_QUIET_MS { break; }
    }
}
