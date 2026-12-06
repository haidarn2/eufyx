//! Keeping what's on screen: a snapshot of the picture (JPEG in Pictures\eufyX), recording live (MP4 in
//! Videos\eufyX, the frames as they came: eufy-media's [`Recorder`] on the player's tap), and saving an event clip
//! (downloaded from the HomeBase again, on its own, straight into an MP4). All local: nothing is sent to the camera
//! but the clip download (a read).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eufy_core::{Backend, RecordedEvent, StreamHandle};
use eufy_media::{Gpu, Recorder, StreamPlayer};

use crate::files;
use crate::rt::{self, Tx};

enum CMsg {
    Snap(Result<PathBuf, String>),
}

/// What the player should show after a capture step.
pub enum Note {
    Hint(String),
    Message(String),
}

struct Clip {
    recorder: Arc<Recorder>,
    handle: Box<dyn StreamHandle>,
    since: Instant,
}

pub struct Capture {
    sn: String,
    name: String,
    gpu: Arc<Gpu>,
    backend: Arc<Backend>,
    tx: Tx<CMsg>,
    rx: std::sync::mpsc::Receiver<CMsg>,
    snapping: bool,
    rec: Option<(Arc<Recorder>, Instant)>,
    /// A recording that's been stopped and is being closed.
    closing: Vec<Arc<Recorder>>,
    clip: Option<Clip>,
}

fn duration_label(ms: i64) -> String {
    let s = (ms.max(0) / 1000) as i32;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

impl Capture {
    pub fn new(ctx: &egui::Context, gpu: Arc<Gpu>, backend: Arc<Backend>, sn: &str, name: &str) -> Capture {
        let (tx, rx) = rt::channel(ctx);
        Capture { sn: sn.to_string(), name: files::clean_name(name), gpu, backend, tx, rx, snapping: false, rec: None, closing: Vec::new(), clip: None }
    }

    /// The picture on screen → Pictures\eufyX (just the lens shown, for a stacked dual-lens camera).
    pub fn snapshot(&mut self, player: &StreamPlayer, lens: &str) {
        if self.snapping {
            return;
        }
        let Some(frame) = player.latest_frame() else { return };
        self.snapping = true;
        let (gpu, lens, base, tx) = (self.gpu.clone(), lens.to_string(), format!("{} {}", self.name, files::now_stamp()), self.tx.clone());
        rt::spawn(async move {
            let r = rt::blocking(move || -> Result<PathBuf, String> {
                let nv12 = frame.read_nv12(&gpu).map_err(|e| e.to_string())?;
                let (w, h) = (frame.width as usize, frame.height as usize);
                let dual = h as f32 > w as f32 * 0.9;
                let half = (h / 2) & !1;
                let (y0, rows) = match (dual, lens.as_str()) { (true, "wide") => (0, half), (true, "ptz") => (h - half, half), _ => (0, h) };
                let bt709 = frame.color.matrix != eufy_media::Matrix::Bt601;
                let bgr = files::nv12_to_bgr(&nv12, w, h, y0, rows, bt709, frame.color.full_range);
                let path = files::unique(&files::pictures_dir().map_err(|e| e.to_string())?, &base, "jpg");
                files::write_jpeg(&path, w as u32, rows as u32, &bgr).map_err(|e| e.to_string())?;
                Ok(path)
            })
            .await
            .unwrap_or_else(|| Err("the snapshot failed".into()));
            tx.send(CMsg::Snap(r));
        });
    }

    pub fn snapping(&self) -> bool { self.snapping }

    /// Recording: how much picture is stored (None: not recording; Some(None): waiting for the first keyframe).
    pub fn recording(&self) -> Option<Option<i64>> {
        self.rec.as_ref().map(|(r, _)| {
            let s = r.status();
            if s.started { Some(s.duration_ms) } else { None }
        })
    }

    pub fn start_recording(&mut self, player: &StreamPlayer) -> Result<(), String> {
        if self.rec.is_some() {
            return Ok(());
        }
        let dir = files::videos_dir().map_err(|e| e.to_string())?;
        let path = files::unique(&dir, &format!("{} live {}", self.name, files::now_stamp()), "mp4");
        let r = Recorder::start(&path, true).map_err(|e| e.to_string())?;
        player.set_tap(Some(r.clone()));
        self.rec = Some((r, Instant::now()));
        Ok(())
    }

    pub fn stop_recording(&mut self, player: &StreamPlayer) {
        if let Some((r, _)) = self.rec.take() {
            player.set_tap(None);
            r.stop();
            self.closing.push(r);
        }
    }

    /// Save `e` as an MP4 (downloaded from the HomeBase again; the player isn't touched).
    pub fn save_clip(&mut self, e: &RecordedEvent) -> Result<(), String> {
        if self.clip.is_some() {
            return Err("a clip is already being saved".into());
        }
        let dir = files::videos_dir().map_err(|e| e.to_string())?;
        let path = files::unique(&dir, &format!("{} event {}", self.name, files::stamp_of(&e.start)), "mp4");
        let recorder = Recorder::start(&path, true).map_err(|e| e.to_string())?;
        let handle = self.backend.event_playback(&self.sn, &e.id, recorder.clone());
        self.clip = Some(Clip { recorder, handle, since: Instant::now() });
        Ok(())
    }

    pub fn saving_clip(&self) -> bool { self.clip.is_some() }

    /// Each frame: finished snapshots, recordings and clips → notes. `live`: the player is on live (a recording
    /// stops when it isn't).
    pub fn tick(&mut self, player: &StreamPlayer, live: bool) -> Vec<Note> {
        let mut out = Vec::new();
        while let Ok(CMsg::Snap(r)) = self.rx.try_recv() {
            self.snapping = false;
            out.push(match r {
                Ok(p) => Note::Hint(format!("Snapshot saved in {}: {}", files::short(&p), p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())),
                Err(e) => Note::Message(format!("Couldn't save the snapshot: {e}")),
            });
        }
        if let Some((r, _)) = &self.rec {
            let s = r.status();
            if !live || s.done.is_some() {
                if s.changed {
                    out.push(Note::Message("Recording stopped: the stream changed format.".into()));
                }
                self.stop_recording(player);
            }
        }
        let mut i = 0;
        while i < self.closing.len() {
            let r = &self.closing[i];
            match r.status().done {
                Some(Ok(sum)) => {
                    out.push(Note::Hint(format!("Recording saved in {}: {} ({})", files::short(r.path()), r.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), duration_label(sum.duration_ms))));
                    self.closing.remove(i);
                }
                Some(Err(e)) => {
                    out.push(Note::Message(format!("The recording wasn't saved: {e}")));
                    self.closing.remove(i);
                }
                None => i += 1,
            }
        }
        if let Some(c) = &self.clip {
            let s = c.recorder.status();
            if let Some(done) = s.done {
                let c = self.clip.take().unwrap();
                c.handle.close();
                out.push(match (done, s.stream_end) {
                    (Ok(sum), Some(None)) => Note::Hint(format!("Clip saved in {}: {} ({})", files::short(c.recorder.path()), c.recorder.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), duration_label(sum.duration_ms))),
                    (Ok(_), end) => {
                        // Ended with an error, or cut short (it took too long): not the whole clip.
                        let _ = std::fs::remove_file(c.recorder.path());
                        Note::Message(format!("Couldn't save the clip: {}", end.flatten().unwrap_or_else(|| "the download took too long".into())))
                    }
                    (Err(e), end) => Note::Message(format!("Couldn't save the clip: {}", end.flatten().unwrap_or(e))),
                });
            } else if c.since.elapsed() > Duration::from_secs(180) {
                c.handle.close();
                c.recorder.stop();
            }
        }
        out
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // A recording closes on its own writer thread (and keeps what it has). A clip cut short is removed.
        if let Some((r, _)) = self.rec.take() {
            r.stop();
        }
        if let Some(c) = self.clip.take() {
            c.handle.close();
            c.recorder.stop();
            std::thread::spawn(move || {
                let t = Instant::now();
                while c.recorder.status().done.is_none() && t.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let s = c.recorder.status();
                if !(matches!(s.done, Some(Ok(_))) && s.stream_end == Some(None)) {
                    let _ = std::fs::remove_file(c.recorder.path());
                }
            });
        }
    }
}
