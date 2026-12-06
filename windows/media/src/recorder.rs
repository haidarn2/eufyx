//! Writes a stream to an MP4 file ([`crate::mp4`]) on a thread of its own, so the network thread that delivers frames
//! never waits on the disk. A [`Recorder`] is a [`MediaSink`]: give it to a stream (an event clip download), or tap
//! the player's frames with it ([`crate::StreamPlayer::set_tap`]) to record what's on screen.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use eufy_core::api::{AudioCodec, MediaSink, VideoCodec};

use crate::mp4::{Mp4Summary, Mp4Writer, PushError};

enum Msg {
    Video(VideoCodec, bool, i64, Vec<u8>),
    Audio(AudioCodec, i64, Vec<u8>),
    Finish,
}

/// How a recording is going.
#[derive(Clone, Debug, Default)]
pub struct RecStatus {
    /// A picture has been stored (the file started at a keyframe).
    pub started: bool,
    pub duration_ms: i64,
    pub bytes: u64,
    /// The file is closed: what it holds, or why it failed (a file without any picture is removed).
    pub done: Option<Result<Mp4Summary, String>>,
    /// The file was closed because the stream changed format (picture size or codec).
    pub changed: bool,
    /// The stream it was given ended: `Some(None)` normally, `Some(Some(error))` with an error.
    pub stream_end: Option<Option<String>>,
}

pub struct Recorder {
    path: PathBuf,
    tx: Mutex<Option<mpsc::Sender<Msg>>>,
    status: Arc<Mutex<RecStatus>>,
}

impl Recorder {
    /// Start a file at `path` (created now). `audio`: store the sound too.
    pub fn start(path: &Path, audio: bool) -> std::io::Result<Arc<Recorder>> {
        let writer = Mp4Writer::create(path, audio)?;
        let (tx, rx) = mpsc::channel::<Msg>();
        let status = Arc::new(Mutex::new(RecStatus::default()));
        let (st, p) = (status.clone(), path.to_path_buf());
        std::thread::Builder::new().name("mp4-writer".into()).spawn(move || write_loop(writer, rx, st, p))?;
        Ok(Arc::new(Recorder { path: path.to_path_buf(), tx: Mutex::new(Some(tx)), status }))
    }

    pub fn path(&self) -> &Path { &self.path }

    pub fn status(&self) -> RecStatus { self.status.lock().unwrap().clone() }

    /// Close the file (in the background: watch [`RecStatus::done`]).
    pub fn stop(&self) {
        if let Some(tx) = self.tx.lock().unwrap().take() {
            let _ = tx.send(Msg::Finish);
        }
    }

    fn send(&self, m: Msg) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(m);
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) { self.stop() }
}

impl MediaSink for Recorder {
    fn on_video(&self, codec: VideoCodec, keyframe: bool, timestamp_ms: i64, _width: u32, _height: u32, data: Vec<u8>) {
        self.send(Msg::Video(codec, keyframe, timestamp_ms, data));
    }
    fn on_audio(&self, timestamp_ms: i64, data: Vec<u8>, codec: AudioCodec) { self.send(Msg::Audio(codec, timestamp_ms, data)); }
    fn on_end(&self, error: Option<String>) {
        self.status.lock().unwrap().stream_end = Some(error);
        self.stop();
    }
}

fn write_loop(mut w: Mp4Writer, rx: mpsc::Receiver<Msg>, status: Arc<Mutex<RecStatus>>, path: PathBuf) {
    let mut failed: Option<String> = None;
    let mut changed = false;
    while let Ok(m) = rx.recv() {
        let r = match m {
            Msg::Video(c, k, t, d) => w.push_video(c, k, t, &d),
            Msg::Audio(c, t, d) => w.push_audio(c, t, &d).map_err(PushError::Io),
            Msg::Finish => break,
        };
        match r {
            Ok(()) => {
                let mut s = status.lock().unwrap();
                s.started = w.started();
                s.duration_ms = w.duration_ms();
                s.bytes = w.bytes();
            }
            Err(PushError::Changed) => {
                changed = true;
                break;
            }
            Err(PushError::Io(e)) => {
                failed = Some(e.to_string());
                break;
            }
        }
    }
    let started = w.started();
    let fin = w.finish().map_err(|e| e.to_string());
    let done = match (failed, fin) {
        (Some(e), _) | (None, Err(e)) => Err(e),
        (None, Ok(_)) if !started => Err("nothing was recorded (no picture arrived)".to_string()),
        (None, Ok(s)) => Ok(s),
    };
    if done.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    let mut s = status.lock().unwrap();
    s.changed = changed;
    s.done = Some(done);
}
