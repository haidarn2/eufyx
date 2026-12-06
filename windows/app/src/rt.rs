//! The app's background work: a small tokio runtime (the core runs its own), and a channel back to the UI thread
//! that wakes it (one repaint per message burst; nothing runs on the UI thread while it's idle).

use std::future::Future;
use std::sync::mpsc;
use std::sync::OnceLock;

static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

pub fn rt() -> &'static tokio::runtime::Runtime {
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("eufyx-bg").enable_all().build().expect("runtime"))
}

pub fn spawn<F: Future<Output = ()> + Send + 'static>(f: F) -> tokio::task::AbortHandle { rt().spawn(f).abort_handle() }

/// Run blocking work (decoding a picture, disk) off the runtime's workers.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> { tokio::task::spawn_blocking(f).await.ok() }

pub async fn sleep_ms(ms: u64) { tokio::time::sleep(std::time::Duration::from_millis(ms)).await }

/// Sends to the UI thread and asks for a redraw.
pub struct Tx<M> {
    tx: mpsc::Sender<M>,
    ctx: egui::Context,
}

impl<M> Clone for Tx<M> {
    fn clone(&self) -> Self { Tx { tx: self.tx.clone(), ctx: self.ctx.clone() } }
}

impl<M: Send + 'static> Tx<M> {
    pub fn send(&self, m: M) {
        if self.tx.send(m).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

pub fn channel<M>(ctx: &egui::Context) -> (Tx<M>, mpsc::Receiver<M>) {
    let (tx, rx) = mpsc::channel();
    (Tx { tx, ctx: ctx.clone() }, rx)
}

/// An abort handle that cancels its task when dropped.
#[derive(Default)]
pub struct Job(Option<tokio::task::AbortHandle>);

impl Job {
    pub fn set(&mut self, h: tokio::task::AbortHandle) {
        if let Some(o) = self.0.replace(h) {
            o.abort();
        }
    }
    pub fn cancel(&mut self) {
        if let Some(o) = self.0.take() {
            o.abort();
        }
    }
    pub fn active(&self) -> bool { self.0.as_ref().map(|h| !h.is_finished()).unwrap_or(false) }
}

impl Drop for Job {
    fn drop(&mut self) { self.cancel() }
}
