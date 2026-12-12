//! Updates from the public GitHub releases: a check at start and twice a day (Settings can turn that off), then
//! one click downloads the release's `eufyx-<ver>-windows-x64.exe` (macOS: `eufyx-<ver>-macos.zip`, the app bundle),
//! checks it against the release's `SHA256SUMS.txt`, puts it in place of the running exe (Windows lets a running exe
//! be renamed out of the way; on macOS the bundle is moved aside the same way) and starts it. The new copy waits for
//! this one to let go of the single-instance lock (`EUFYX_UPDATED`).
//!
//! A release counts as newer when its version is higher, or (Windows) when it's the same version re-published: a
//! different exe uploaded after this one was built (a build made here after the release is never "updated" back to
//! it). macOS can't compare its bundle with a zip, so only a higher version counts there.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{Align2, Id, Pos2, Rect, Ui, Vec2};
use sha2::{Digest, Sha256};

use crate::model::Model;
use crate::rt::{self, Tx};
use crate::theme::*;
use crate::widgets::*;

const LATEST: &str = "https://api.github.com/repos/haidarn2/eufyx/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/haidarn2/eufyx/releases/latest";
#[cfg(windows)]
const ASSET_SUFFIX: &str = "-windows-x64.exe";
#[cfg(target_os = "macos")]
const ASSET_SUFFIX: &str = "-macos.zip";
const EVERY: Duration = Duration::from_secs(12 * 3600);
const FIRST_AFTER: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release, f32),
    /// Swapped in and started: this copy is quitting.
    Restarting,
    Failed(String),
}

enum Msg {
    Checked(Result<Option<Release>, String>, bool),
    Progress(f32),
    Installed(Result<(), String>),
}

pub struct Updater {
    pub state: State,
    tx: Option<Tx<Msg>>,
    rx: Option<std::sync::mpsc::Receiver<Msg>>,
    started: Instant,
    last_check: Option<Instant>,
}

impl Default for Updater {
    fn default() -> Self { Updater { state: State::Idle, tx: None, rx: None, started: Instant::now(), last_check: None } }
}

impl Updater {
    /// Every frame: the scheduled checks and results from the background.
    pub fn show(&mut self, ui: &Ui, m: &mut Model) {
        if self.tx.is_none() {
            let (tx, rx) = rt::channel(ui.ctx());
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        while let Some(msg) = self.rx.as_ref().and_then(|r| r.try_recv().ok()) {
            match msg {
                Msg::Checked(r, asked) => {
                    m.log(&format!("[update] checked: {}", match &r { Ok(Some(rel)) => format!("{} available", rel.version), Ok(None) => "up to date".into(), Err(e) => e.clone() }));
                    self.state = match r {
                        Ok(Some(rel)) => State::Available(rel),
                        Ok(None) => State::UpToDate,
                        Err(e) => {
                            m.log(&format!("[update] check failed: {e}"));
                            if asked { State::Failed(e) } else { State::Idle }
                        }
                    };
                }
                Msg::Progress(p) => {
                    if let State::Downloading(r, _) = &self.state {
                        self.state = State::Downloading(r.clone(), p);
                    }
                }
                Msg::Installed(Ok(())) => {
                    m.log("[update] new exe in place and started: quitting");
                    self.state = State::Restarting;
                }
                Msg::Installed(Err(e)) => {
                    m.log(&format!("[update] failed: {e}"));
                    self.state = State::Failed(e);
                }
            }
        }
        // Tests: `EUFYX_SELFTEST=update` checks at once and installs what it finds (this copy is replaced).
        let selftest = std::env::var("EUFYX_SELFTEST").as_deref() == Ok("update");
        if selftest {
            if self.last_check.is_none() { self.check(true); }
            if matches!(self.state, State::Available(_)) { self.install(); }
        }
        let due = match self.last_check {
            None => self.started.elapsed() >= FIRST_AFTER,
            Some(t) => t.elapsed() >= EVERY,
        };
        if due && m.settings.auto_update() && matches!(self.state, State::Idle | State::UpToDate | State::Failed(_)) {
            self.check(false);
        }
        ui.ctx().request_repaint_after(Duration::from_secs(30));
    }

    pub fn check(&mut self, asked: bool) {
        let Some(tx) = self.tx.clone() else { return };
        self.last_check = Some(Instant::now());
        self.state = State::Checking;
        rt::spawn(async move { tx.send(Msg::Checked(latest().await, asked)) });
    }

    pub fn install(&mut self) {
        let State::Available(rel) = &self.state else { return };
        let rel = rel.clone();
        let Some(tx) = self.tx.clone() else { return };
        self.state = State::Downloading(rel.clone(), 0.0);
        rt::spawn(async move {
            let r = download_and_swap(&rel, &tx).await;
            // The new copy is waiting for this one to go. Quit from here, not from the frame that reads the message
            // below: with the window hidden or minimised none is drawn, and the new copy would give up waiting.
            let started = r.is_ok();
            tx.send(Msg::Installed(r));
            if started { crate::tray::post(crate::UserEvent::Quit); }
        });
    }

    /// The top bar's part, after the name: this copy's version, and while a newer one is out a button that installs
    /// it (then how far that has got, or that it failed, to try again). `left_center`: where it starts.
    pub fn top_bar(&mut self, ui: &Ui, left_center: Pos2) {
        let v = text(ui, left_center, Align2::LEFT_CENTER, format!("v{}", env!("CARGO_PKG_VERSION")), font(12.5), MUTED);
        let (label, can) = match &self.state {
            State::Available(rel) => (format!("Update to {}", rel.version), true),
            State::Downloading(_, p) => (format!("Updating… {:.0}%", p * 100.0), false),
            State::Restarting => ("Restarting…".to_string(), false),
            // (Why: in Settings.)
            State::Failed(_) => ("Couldn't update · Retry".to_string(), true),
            _ => return,
        };
        let failed = matches!(self.state, State::Failed(_));
        let color = if failed { BAD } else { ACCENT };
        let w = text_width(ui, &label, bold(12.5)) + 22.0;
        let r = Rect::from_min_size(Pos2::new(v.right() + 10.0, left_center.y - 13.0), Vec2::new(w, 26.0));
        let resp = click_enabled(ui, r, Id::unique("update-top"), can);
        ui.painter().rect_filled(r, 13, color.gamma_multiply(if can && resp.hovered() { 0.32 } else { 0.2 }));
        text(ui, r.center(), Align2::CENTER_CENTER, &label, bold(12.5), color);
        if can {
            let resp = resp.on_hover_text(if failed { "Look for the update again (Settings says what went wrong)" } else { "Download it and restart eufyX" });
            if resp.clicked() {
                if failed { self.check(true) } else { self.install() }
            }
        }
        if !can {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    /// The Settings rows: what's installed, the state, and the button for it.
    pub fn settings_rows(&mut self, ui: &mut Ui, m: &mut Model) {
        let on = m.settings.auto_update();
        if crate::settings_page::toggle_row(ui, crate::icons::Icon::Refresh, "Check for updates", "Look for a new eufyX on GitHub at start and twice a day.", on, Id::unique("set-autoupdate")) {
            m.settings.set_auto_update(!on);
        }
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 50.0), egui::Sense::hover());
        let (line, color, button): (String, _, Option<&str>) = match &self.state {
            State::Idle => (format!("Version {}", env!("CARGO_PKG_VERSION")), MUTED, Some("Check now")),
            State::Checking => ("Checking…".into(), MUTED, None),
            State::UpToDate => (format!("Version {} is the latest", env!("CARGO_PKG_VERSION")), MUTED, Some("Check again")),
            State::Available(rel) => (format!("Version {} is available", rel.version), TEXT, Some("Update")),
            State::Downloading(_, p) => (format!("Downloading… {:.0}%", p * 100.0), MUTED, None),
            State::Restarting => ("Restarting…".into(), MUTED, None),
            State::Failed(e) => (format!("Couldn't update: {e}"), BAD, Some("Try again")),
        };
        let bw = button.map(|b| text_width(ui, b, bold(13.0)) + 28.0).unwrap_or(0.0);
        text_clipped(ui, Pos2::new(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, &line, font(13.5), color, r.width() - bw - 40.0);
        if matches!(self.state, State::Checking | State::Downloading(..) | State::Restarting) {
            spinner(ui, Pos2::new(r.right() - 26.0, r.center().y), 8.0, ACCENT, 2.0);
        }
        if let Some(b) = button {
            let br = Rect::from_min_size(Pos2::new(r.right() - 12.0 - bw, r.center().y - 16.0), Vec2::new(bw, 32.0));
            let resp = click(ui, br, Id::unique("set-update-btn"));
            ui.painter().rect_filled(br, 10, if resp.hovered() { LINE } else { PANEL2 });
            text(ui, br.center(), Align2::CENTER_CENTER, b, bold(13.0), ACCENT);
            if resp.clicked() {
                match &self.state {
                    State::Available(_) => self.install(),
                    _ => self.check(true),
                }
            }
        }
    }
}

/// At start: a previous update's leftover, and (after an update) wait for the old copy to quit before taking over.
pub fn after_start() {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_path(&exe));
    }
    #[cfg(target_os = "macos")]
    if let Some(b) = bundle() {
        let _ = std::fs::remove_dir_all(old_path(&b));
    }
}

/// The new copy just started by an update: true once the old one has let go of the single-instance lock.
pub fn wait_for_old_copy(claim: impl Fn() -> bool) -> bool {
    if std::env::var_os("EUFYX_UPDATED").is_none() {
        return claim();
    }
    std::env::remove_var("EUFYX_UPDATED");
    for _ in 0..100 {
        if claim() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Where the running exe (macOS: app bundle) is moved aside to while its update goes in.
#[cfg(windows)]
fn old_path(exe: &Path) -> PathBuf { exe.with_extension("exe.old") }
#[cfg(target_os = "macos")]
fn old_path(bundle: &Path) -> PathBuf { bundle.with_extension("app.old") }

/// The app bundle this copy runs from (None: run outside one).
#[cfg(target_os = "macos")]
fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|x| x == "app")).map(Path::to_path_buf)
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(if cfg!(target_os = "macos") { concat!("eufyX/", env!("CARGO_PKG_VERSION"), " (macOS)") } else { concat!("eufyX/", env!("CARGO_PKG_VERSION"), " (Windows)") })
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())
}

/// The latest release, if it's newer than this copy.
async fn latest() -> Result<Option<Release>, String> {
    let c = client()?;
    let j: serde_json::Value = c.get(LATEST).header("Accept", "application/vnd.github+json").send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))?;
    let version = j["tag_name"].as_str().unwrap_or("").trim_start_matches('v').to_string();
    let assets = j["assets"].as_array().cloned().unwrap_or_default();
    let find = |pred: &dyn Fn(&str) -> bool| assets.iter().find(|a| a["name"].as_str().is_some_and(pred)).cloned();
    let Some(exe) = find(&|n| n.ends_with(ASSET_SUFFIX)) else { return Ok(None) };
    let name = exe["name"].as_str().unwrap_or("").to_string();
    let url = exe["browser_download_url"].as_str().unwrap_or("").to_string();
    let uploaded = exe["updated_at"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t| t.timestamp()).unwrap_or(0);
    let Some(sums) = find(&|n| n == "SHA256SUMS.txt") else { return Err("the release has no checksums".into()) };
    let sums = c.get(sums["browser_download_url"].as_str().unwrap_or("")).send().await.map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
    let Some(sha256) = checksum_for(&sums, &name) else { return Err("the release's checksums don't list the exe".into()) };
    let rel = Release { version, url, sha256 };
    #[cfg(windows)]
    let mine = rt::blocking(|| own_exe()).await.flatten();
    #[cfg(target_os = "macos")]
    let mine: Option<(String, i64)> = None;
    Ok(if is_newer(env!("CARGO_PKG_VERSION"), &rel.version, mine.as_ref().map(|(h, t)| (h.as_str(), *t)), &rel.sha256, uploaded) { Some(rel) } else { None })
}

/// This exe's SHA-256 and when it was written (unix seconds).
#[cfg(windows)]
fn own_exe() -> Option<(String, i64)> {
    let exe = std::env::current_exe().ok()?;
    let bytes = std::fs::read(&exe).ok()?;
    let t = std::fs::metadata(&exe).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    Some((hex(&Sha256::digest(&bytes)), t))
}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// `sha256 *name` (or `sha256  name`) lines: the hash for `name`.
fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (h, n) = l.trim().split_once(char::is_whitespace)?;
        (n.trim().trim_start_matches('*') == name).then(|| h.to_ascii_lowercase())
    })
}

/// "0.1.0" as [0, 1] (trailing zeros dropped, so "0.1" is the same version).
fn version_parts(v: &str) -> Vec<u64> {
    let mut p: Vec<u64> = v.split(['.', '-']).map(|p| p.parse().unwrap_or(0)).collect();
    while p.last() == Some(&0) {
        p.pop();
    }
    p
}

/// Newer: a higher version; or the same version with a different exe uploaded after this one was built.
fn is_newer(mine: &str, theirs: &str, own: Option<(&str, i64)>, their_sha: &str, uploaded: i64) -> bool {
    let (a, b) = (version_parts(mine), version_parts(theirs));
    if b != a {
        return b > a;
    }
    match own {
        Some((hash, built)) => hash != their_sha && uploaded > built + 60,
        None => false,
    }
}

async fn download_and_swap(rel: &Release, tx: &Tx<Msg>) -> Result<(), String> {
    let c = client()?;
    let mut resp = c.get(&rel.url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
    let total = resp.content_length().unwrap_or(0) as f32;
    let mut bytes = Vec::new();
    let mut last = Instant::now();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        bytes.extend_from_slice(&chunk);
        if total > 0.0 && last.elapsed() > Duration::from_millis(200) {
            last = Instant::now();
            tx.send(Msg::Progress(bytes.len() as f32 / total));
        }
    }
    if hex(&Sha256::digest(&bytes)) != rel.sha256 {
        return Err("the download doesn't match the release's checksum".into());
    }
    rt::blocking(move || swap(&bytes)).await.unwrap_or_else(|| Err("the update stopped".into()))
}

/// Put the new exe in place of this one and start it.
#[cfg(windows)]
fn swap(bytes: &[u8]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = exe.with_extension("exe.new");
    let old = old_path(&exe);
    let place = |e: std::io::Error| format!("can't replace {} ({e}); download it from the releases page", exe.display());
    std::fs::write(&new, &bytes).map_err(place)?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(place)?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(place(e));
    }
    std::process::Command::new(&exe).env("EUFYX_UPDATED", "1").spawn().map_err(|e| format!("the new version didn't start ({e})"))?;
    Ok(())
}

/// Unpack the new bundle beside this one, move this one aside, put the new one in its place and start it.
#[cfg(target_os = "macos")]
fn swap(zip: &[u8]) -> Result<(), String> {
    let bundle = bundle().ok_or("this copy isn't in eufyX.app; download it from the releases page")?;
    let dir = bundle.parent().ok_or("no folder")?;
    let place = |e: std::io::Error| format!("can't replace {} ({e}); download it from the releases page", bundle.display());
    let work = dir.join(".eufyX-update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(place)?;
    let done = (|| {
        let file = work.join("update.zip");
        std::fs::write(&file, zip).map_err(place)?;
        let unpacked = work.join("app");
        let ok = std::process::Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&file).arg(&unpacked).status().is_ok_and(|s| s.success());
        let new = std::fs::read_dir(&unpacked)
            .ok()
            .and_then(|mut d| d.find_map(|e| e.ok().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "app"))))
            .filter(|_| ok)
            .ok_or("the download has no app in it")?;
        let old = old_path(&bundle);
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(&bundle, &old).map_err(place)?;
        if let Err(e) = std::fs::rename(&new, &bundle) {
            let _ = std::fs::rename(&old, &bundle);
            return Err(place(e));
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    done?;
    let exe = bundle.join("Contents/MacOS/eufyx");
    std::process::Command::new(&exe).env("EUFYX_UPDATED", "1").spawn().map_err(|e| format!("the new version didn't start ({e})"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions() {
        assert!(is_newer("0.1.0", "0.1.1", None, "x", 0));
        assert!(is_newer("0.1.9", "0.2.0", None, "x", 0));
        assert!(!is_newer("0.2.0", "0.1.9", None, "x", 0));
        assert!(!is_newer("0.1.0", "0.1.0", None, "x", 0));
        assert!(!is_newer("0.1.0", "0.1", None, "x", 0));
        assert!(is_newer("0.1", "0.1.1", None, "x", 0));
    }

    #[test]
    fn same_version_republished() {
        // A different exe uploaded after this one was built: newer.
        assert!(is_newer("0.1.0", "0.1.0", Some(("aa", 1000)), "bb", 5000));
        // The same exe (this is the release): not.
        assert!(!is_newer("0.1.0", "0.1.0", Some(("bb", 1000)), "bb", 5000));
        // Built here after the release went up: not.
        assert!(!is_newer("0.1.0", "0.1.0", Some(("aa", 9000)), "bb", 5000));
    }

    #[test]
    fn checksums() {
        let s = "393cc8 *eufyx-0.1.0-android.apk\nABCDEF *eufyx-0.1.0-windows-x64.exe\n0e84  eufyx-0.1.0-web.zip\n";
        assert_eq!(checksum_for(s, "eufyx-0.1.0-windows-x64.exe").as_deref(), Some("abcdef"));
        assert_eq!(checksum_for(s, "eufyx-0.1.0-web.zip").as_deref(), Some("0e84"));
        assert_eq!(checksum_for(s, "nope"), None);
    }
}
