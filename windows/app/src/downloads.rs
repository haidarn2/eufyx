//! Downloading event clips, asked for by an event row (the Events tab, the player's list) or a selection of events:
//! each recording is read from the HomeBase again and written straight into an MP4 in Videos\eufyX, one at a time.
//! It runs at the app level, so a download carries on when the row scrolls away or the player closes. Nothing is
//! sent to the HomeBase but the recording reads.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Pos2, Rect, Ui, Vec2};
use eufy_core::{RecordedEvent, StreamHandle};
use eufy_media::Recorder;

use crate::files;
use crate::model::Model;
use crate::theme::*;
use crate::widgets::*;

fn queue_id() -> Id { Id::unique("download-requests") }
fn busy_id() -> Id { Id::unique("download-busy") }
fn saved_id() -> Id { Id::unique("download-saved") }
fn key(sn: &str, id: &str) -> String { format!("{sn}/{id}") }

/// Ask for these events' clips (from inside a row: they start on the app's next pass).
pub fn request(ctx: &egui::Context, list: Vec<RecordedEvent>) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<RecordedEvent>>(queue_id()).extend(list));
    ctx.request_repaint();
}

/// Whether this event's clip is waiting or downloading (a row shows a spinner then).
pub fn busy(ctx: &egui::Context, e: &RecordedEvent) -> bool {
    ctx.data(|d| d.get_temp::<Arc<HashSet<String>>>(busy_id()).is_some_and(|s| s.contains(&key(&e.sn, &e.id))))
}

/// Whether this event's clip was saved since the events page was last opened (a row shows a check then).
pub fn saved(ctx: &egui::Context, e: &RecordedEvent) -> bool {
    ctx.data(|d| d.get_temp::<Arc<HashSet<String>>>(saved_id()).is_some_and(|s| s.contains(&key(&e.sn, &e.id))))
}

/// Leaving the events page: the rows' checks go.
pub fn forget_saved(ctx: &egui::Context) { ctx.data_mut(|d| d.remove::<Arc<HashSet<String>>>(saved_id())) }

struct Clip {
    e: RecordedEvent,
    recorder: Arc<Recorder>,
    handle: Box<dyn StreamHandle>,
    since: Instant,
}

#[derive(Default)]
pub struct Downloads {
    queue: VecDeque<RecordedEvent>,
    current: Option<Clip>,
    /// This run of downloads (reset when the queue empties): how many asked, saved, and the errors.
    asked: usize,
    saved: Vec<PathBuf>,
    errors: Vec<String>,
    /// What finished, shown for a few seconds (click: show the file in Explorer).
    note: Option<(String, Color32, Instant, Option<PathBuf>)>,
    selftest_done: bool,
}

/// The longest one clip may take (a stalled download is given up).
const MAX: Duration = Duration::from_secs(180);

impl Downloads {
    pub fn show(&mut self, ui: &Ui, m: &mut Model) {
        // Tests: `EUFYX_SELFTEST=download` downloads the newest event's clip once the events are listed.
        if !self.selftest_done && std::env::var("EUFYX_SELFTEST").as_deref() == Ok("download") {
            if let Some(e) = m.events.days.iter().flat_map(|d| d.events.iter().flatten()).next() {
                self.selftest_done = true;
                request(ui.ctx(), vec![e.clone()]);
            }
        }
        let asked: Vec<RecordedEvent> = ui.ctx().data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<RecordedEvent>>(queue_id())));
        for e in asked {
            let k = key(&e.sn, &e.id);
            let known = self.current.as_ref().is_some_and(|c| key(&c.e.sn, &c.e.id) == k) || self.queue.iter().any(|q| key(&q.sn, &q.id) == k);
            if !known {
                if self.current.is_none() && self.queue.is_empty() {
                    self.asked = 0;
                    self.saved.clear();
                    self.errors.clear();
                }
                self.asked += 1;
                self.queue.push_back(e);
            }
        }
        self.poll(ui.ctx(), m);
        while self.current.is_none() {
            let Some(e) = self.queue.pop_front() else { break };
            if let Err(err) = self.start(m, e) {
                self.errors.push(err);
            }
        }
        if self.current.is_none() && self.queue.is_empty() && self.asked > 0 {
            self.finish_run();
        }
        let busy: HashSet<String> = self.current.iter().map(|c| key(&c.e.sn, &c.e.id)).chain(self.queue.iter().map(|e| key(&e.sn, &e.id))).collect();
        ui.ctx().data_mut(|d| d.insert_temp(busy_id(), Arc::new(busy)));
        self.draw(ui);
    }

    fn start(&mut self, m: &mut Model, e: RecordedEvent) -> Result<(), String> {
        let name = m.home.cameras.iter().find(|c| c.sn == e.sn).map(|c| c.name.clone()).unwrap_or_else(|| "camera".into());
        let dir = files::videos_dir().map_err(|x| x.to_string())?;
        let path = files::unique(&dir, &format!("{} event {}", files::clean_name(&name), files::stamp_of(&e.start)), "mp4");
        let recorder = Recorder::start(&path, true).map_err(|x| x.to_string())?;
        let handle = m.backend.event_playback(&e.sn, &e.id, recorder.clone());
        m.log(&format!("[app] downloading an event clip ({} of {})", self.asked - self.queue.len(), self.asked));
        self.current = Some(Clip { e, recorder, handle, since: Instant::now() });
        Ok(())
    }

    fn poll(&mut self, ctx: &egui::Context, m: &mut Model) {
        let Some(c) = &self.current else { return };
        let s = c.recorder.status();
        let Some(done) = s.done else {
            if c.since.elapsed() > MAX {
                c.handle.close();
                c.recorder.stop();
            }
            return;
        };
        let c = self.current.take().unwrap();
        c.handle.close();
        match (done, s.stream_end) {
            (Ok(_), Some(None)) => {
                self.saved.push(c.recorder.path().to_path_buf());
                let k = key(&c.e.sn, &c.e.id);
                ctx.data_mut(|d| {
                    let mut s = d.get_temp::<Arc<HashSet<String>>>(saved_id()).map(|a| (*a).clone()).unwrap_or_default();
                    s.insert(k);
                    d.insert_temp(saved_id(), Arc::new(s));
                });
            }
            (Ok(_), end) => {
                // Ended with an error, or cut short (it took too long): not the whole clip.
                let _ = std::fs::remove_file(c.recorder.path());
                self.errors.push(end.flatten().unwrap_or_else(|| "the download took too long".into()));
            }
            (Err(e), end) => self.errors.push(end.flatten().unwrap_or(e)),
        }
        if let Some(e) = self.errors.last() {
            m.log(&format!("[app] clip download failed: {e}"));
        }
    }

    fn finish_run(&mut self) {
        let (n, ok) = (self.asked, self.saved.len());
        let last = self.saved.last().cloned();
        let folder = last.as_deref().map(files::short).unwrap_or_else(|| "Videos\\eufyX".into());
        self.note = Some(match (ok, self.errors.first()) {
            (_, None) if n == 1 => (format!("Clip saved in {folder}: {}", last.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().to_string()).unwrap_or_default()), TEXT, Instant::now(), last),
            (_, None) => (format!("{n} clips saved in {folder}"), TEXT, Instant::now(), last),
            (0, Some(e)) if n == 1 => (format!("Couldn't download the clip: {e}"), BAD, Instant::now(), None),
            (0, Some(e)) => (format!("Couldn't download the clips: {e}"), BAD, Instant::now(), None),
            (_, Some(e)) => (format!("{ok} of {n} clips saved in {folder}; the rest failed: {e}"), WARN, Instant::now(), last),
        });
        self.asked = 0;
        self.saved.clear();
        self.errors.clear();
    }

    fn draw(&mut self, ui: &Ui) {
        let r = ui.ctx().content_rect();
        let center = Pos2::new(r.center().x, r.bottom() - 160.0);
        if self.current.is_some() {
            let done = self.asked - self.queue.len() - 1;
            let s = if self.asked == 1 { "Downloading the clip…".to_string() } else { format!("Downloading clip {} of {}…", done + 1, self.asked) };
            crate::dialog::toast(ui, center, &s, TEXT, r.width() - 32.0);
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            return;
        }
        let Some((s, c, at, path)) = &self.note else { return };
        if at.elapsed() > Duration::from_secs(6) {
            self.note = None;
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        let Some(p) = path else {
            crate::dialog::toast(ui, center, s, *c, r.width() - 32.0);
            return;
        };
        // Saved: the note offers to show the file.
        let action = "Show";
        let max_w = r.width() - 32.0;
        let tw = text_width(ui, s, font(13.0)).min(max_w - 24.0 - 60.0);
        let w = tw + 24.0 + text_width(ui, action, bold(13.0)) + 18.0;
        let tr = Rect::from_center_size(center, Vec2::new(w, 32.0));
        let resp = click(ui, tr, Id::unique("download-show"));
        ui.painter().rect_filled(tr, 10, if resp.hovered() { LINE } else { PANEL2 });
        text_clipped(ui, Pos2::new(tr.left() + 12.0, tr.center().y), Align2::LEFT_CENTER, s, font(13.0), *c, tw);
        text(ui, Pos2::new(tr.right() - 12.0, tr.center().y), Align2::RIGHT_CENTER, action, bold(13.0), ACCENT);
        if resp.clicked() {
            // (Explorer wants /select,"path" as is: a whole quoted argument, as .arg() makes one, opens Documents.)
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
            self.note = None;
        }
    }
}

impl Drop for Downloads {
    fn drop(&mut self) {
        // A clip cut short when the app closes is removed.
        if let Some(c) = self.current.take() {
            c.handle.close();
            c.recorder.stop();
            std::thread::spawn(move || {
                let t = Instant::now();
                while c.recorder.status().done.is_none() && t.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = std::fs::remove_file(c.recorder.path());
            });
        }
    }
}
