//! The macOS counterpart of the Windows tray module: the menu-bar icon (Open eufyX / Quit), the Dock icon's click
//! bringing a hidden window back, waking from sleep, one running copy, and "Open at login" (a launch agent that
//! starts the app hidden).
//!
//! What they want goes to the event loop as a [`UserEvent`]. The menu-bar icon and the Dock hook need the running
//! application: [`install`] is called from the event loop (when the window is made), on the main thread.

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

use block2::RcBlock;
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::sel;
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::NSNotification;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;

/// The launch agent's name (and the bundle's identifier).
const LABEL: &str = "dev.eufyfix.eufyx";

static PROXY: OnceLock<Mutex<EventLoopProxy<UserEvent>>> = OnceLock::new();

thread_local! {
    /// The menu-bar icon (main thread only), while installed.
    static TRAY: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
}

/// Where background threads (a notification's click) send what the UI should do.
pub fn set_proxy(p: EventLoopProxy<UserEvent>) { let _ = PROXY.set(Mutex::new(p)); }

pub fn post(ev: UserEvent) {
    if let Some(p) = PROXY.get() {
        let _ = p.lock().unwrap().send_event(ev);
    }
}

/// True when this is the only copy running (the claim, a lock on a file, lasts until the process exits). macOS never
/// starts a second copy of the bundle itself; this keeps a second run outside it (or an update's new copy, until the
/// old one quits) from running alongside.
pub fn claim_single_instance() -> bool {
    use std::os::fd::IntoRawFd;
    let path = crate::store::data_dir().join("running.lock");
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path) else { return true };
    let fd = f.into_raw_fd();
    if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        // (The descriptor is kept open: it's the claim.)
        true
    } else {
        unsafe { libc::close(fd) };
        false
    }
}

/// The menu-bar icon, the Dock icon's click and the wake-up notice (once, from the event loop).
pub fn install() {
    if installed() {
        return;
    }
    let menu = Menu::new();
    let open = MenuItem::new("Open eufyX", true, None);
    let quit = MenuItem::new("Quit eufyX", true, None);
    let _ = menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit]);
    let (open_id, quit_id) = (open.id().clone(), quit.id().clone());
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if e.id == open_id {
            post(UserEvent::Show);
        } else if e.id == quit_id {
            post(UserEvent::Quit);
        }
    }));
    let icon = Icon::from_rgba(template_icon(), ICON_PX, ICON_PX).ok();
    let mut b = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("eufyX").with_icon_as_template(true);
    if let Some(i) = icon {
        b = b.with_icon(i);
    }
    if let Ok(t) = b.build() {
        TRAY.with(|c| *c.borrow_mut() = Some(t));
    }
    hook_reopen();
    watch_wake();
}

/// Take the icon away (quitting).
pub fn remove() { TRAY.with(|c| c.borrow_mut().take()); }

pub fn installed() -> bool { TRAY.with(|c| c.borrow().is_some()) }

/// The Dock icon clicked (or the app opened again) while it runs: show the window. winit's application delegate has no
/// such method, so it's added to its class.
fn hook_reopen() {
    extern "C-unwind" fn reopen(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject, _visible: Bool) -> Bool {
        post(UserEvent::Show);
        Bool::YES
    }
    let Some(cls) = AnyClass::get(c"WinitApplicationDelegate") else { return };
    // BOOL is `bool` on Apple silicon, `signed char` on Intel.
    let types = if cfg!(target_arch = "aarch64") { c"B@:@B" } else { c"c@:@c" };
    unsafe {
        let imp: objc2::runtime::Imp = std::mem::transmute(reopen as extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, Bool) -> Bool);
        objc2::ffi::class_addMethod(cls as *const AnyClass as *mut AnyClass, sel!(applicationShouldHandleReopen:hasVisibleWindows:), imp, types.as_ptr());
    }
}

/// Back from sleep: connections from before are dead.
fn watch_wake() {
    let block = RcBlock::new(|_n: NonNull<NSNotification>| post(UserEvent::Wake));
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let token = unsafe { center.addObserverForName_object_queue_usingBlock(Some(NSWorkspaceDidWakeNotification), None, None, &block) };
    // (Observed for the app's life.)
    std::mem::forget(token);
}

/// "Open at login": a launch agent that opens the app hidden (`--tray`) at log-in, or none.
pub fn set_autostart(on: bool) {
    let Some(home) = std::env::var_os("HOME") else { return };
    let path = PathBuf::from(home).join("Library/LaunchAgents").join(format!("{LABEL}.plist"));
    if !on {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    // Only from the app bundle (opened through Launch Services, as a click would): this runs at every start, and a
    // build run outside one (cargo run) would otherwise take the login item over.
    let Some(bundle) = exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|x| x == "app")).map(|p| p.to_path_buf()) else { return };
    let args: Vec<String> = vec!["/usr/bin/open".into(), "-g".into(), "-a".into(), bundle.display().to_string(), "--args".into(), "--tray".into()];
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let args: String = args.iter().map(|a| format!("<string>{}</string>", esc(a))).collect();
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict><key>Label</key><string>{LABEL}</string><key>ProgramArguments</key><array>{args}</array>\
         <key>RunAtLoad</key><true/></dict></plist>\n"
    );
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::store::write_atomic(&path, plist.as_bytes());
}

const ICON_PX: u32 = 36;

/// The menu-bar icon (18 points at 2x), a template image macOS tints for the menu bar: the brand mark's rounded square
/// with its two crossed strokes cut out of it.
fn template_icon() -> Vec<u8> {
    let n = ICON_PX as f32;
    // The tile, a little inside the icon; the mark's proportions (strokes 34%..66% of the tile, 9.4% thick, corners
    // 23%), the strokes a bit bolder to read at this size.
    let (t0, t1) = (2.0, n - 2.0);
    let side = t1 - t0;
    let radius = side * 0.23;
    let (s0, s1, half) = (t0 + side * 0.32, t0 + side * 0.68, side * 0.065);
    let seg = |px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
    };
    let mut out = Vec::with_capacity((n * n) as usize * 4);
    for y in 0..ICON_PX {
        for x in 0..ICON_PX {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // Inside the rounded square (signed distance, antialiased over a pixel).
            let (cx, cy) = ((t0 + t1) / 2.0, (t0 + t1) / 2.0);
            let (qx, qy) = ((px - cx).abs() - (side / 2.0 - radius), (py - cy).abs() - (side / 2.0 - radius));
            let d_tile = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius;
            let tile = (0.5 - d_tile).clamp(0.0, 1.0);
            let d_x = seg(px, py, s0, s0, s1, s1).min(seg(px, py, s1, s0, s0, s1)) - half;
            let stroke = (0.5 - d_x).clamp(0.0, 1.0);
            let a = (tile * (1.0 - stroke) * 255.0).round() as u8;
            out.extend_from_slice(&[0, 0, 0, a]);
        }
    }
    out
}
