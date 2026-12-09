//! The notification-area icon (Open eufyX / Quit), one running copy of the app, "Start with Windows", and the app's
//! identity for toasts (an AppUserModelID registered under HKCU, as an unpackaged app needs).
//!
//! The tray icon talks to a hidden window of our own on the UI thread (winit's message loop dispatches to it); what
//! it wants goes to the event loop as a [`UserEvent`]. A second launch finds that window by its class, asks the first
//! copy to show itself, and exits.

use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegCreateKeyExW, RegDeleteKeyValueW, RegSetValueExW, RegCloseKey, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{SetCurrentProcessExplicitAppUserModelID, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::*;
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;

/// The app's identity for toasts and the taskbar.
pub const AUMID: &str = "eufyX";
const CLASS: PCWSTR = w!("eufyX.tray");
const WM_TRAY: u32 = WM_APP + 1;
/// From a second launch: show the window.
const WM_SHOW_FROM_OTHER: u32 = WM_APP + 2;
const ID_OPEN: usize = 1;
const ID_QUIT: usize = 2;
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: PCWSTR = w!("eufyX");

static PROXY: OnceLock<Mutex<EventLoopProxy<UserEvent>>> = OnceLock::new();
static TRAY_HWND: Mutex<isize> = Mutex::new(0);
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

/// Where background threads (a toast's click) send what the UI should do.
pub fn set_proxy(p: EventLoopProxy<UserEvent>) { let _ = PROXY.set(Mutex::new(p)); }

pub fn post(ev: UserEvent) {
    if let Some(p) = PROXY.get() {
        let _ = p.lock().unwrap().send_event(ev);
    }
}

/// True when this is the only copy running (the claim lasts until the process exits).
pub fn claim_single_instance() -> bool {
    unsafe {
        match CreateMutexW(None, false, w!("Local\\eufyX.single-instance")) {
            // (The handle is kept: it's the claim.)
            // (Not ours: let go of the handle, or the lock would outlive the other copy; see updates.rs.)
            Ok(h) => GetLastError() != ERROR_ALREADY_EXISTS || {
                let _ = windows::Win32::Foundation::CloseHandle(h);
                false
            },
            Err(_) => true,
        }
    }
}

/// A second launch: ask the running copy to show its window.
pub fn show_other_instance() {
    for _ in 0..20 {
        unsafe {
            if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
                if !h.is_invalid() {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    // Let it come to the front (we have the user's launch, so we may hand that on).
                    let _ = AllowSetForegroundWindow(pid);
                    let _ = PostMessageW(Some(h), WM_SHOW_FROM_OTHER, WPARAM(0), LPARAM(0));
                    return;
                }
            }
        }
        // The first copy may still be starting.
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

fn hinstance() -> windows::Win32::Foundation::HINSTANCE { unsafe { GetModuleHandleW(PCWSTR::null()).map(Into::into).unwrap_or_default() } }

/// The tray icon and its hidden window (call on the UI thread, once).
pub fn install() {
    unsafe {
        let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinstance(), lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&wc);
        // A plain hidden top-level window (not message-only: those don't get "TaskbarCreated" broadcasts).
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, w!("eufyX"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(hinstance()), None) else { return };
        *TRAY_HWND.lock().unwrap() = hwnd.0 as isize;
        add_icon(hwnd);
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() };
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    unsafe {
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        // The app icon embedded by build.rs (resource 1).
        if let Ok(h) = LoadImageW(Some(hinstance()), PCWSTR(1 as _), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR) {
            d.hIcon = HICON(h.0);
        }
    }
    for (i, c) in "eufyX".encode_utf16().enumerate() {
        d.szTip[i] = c;
    }
    d
}

unsafe fn add_icon(hwnd: HWND) {
    let d = icon_data(hwnd);
    let _ = Shell_NotifyIconW(NIM_ADD, &d);
}

/// Take the icon away (quitting).
pub fn remove() {
    let h = *TRAY_HWND.lock().unwrap();
    if h == 0 {
        return;
    }
    unsafe {
        let d = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: HWND(h as _), uID: 1, ..Default::default() };
        let _ = Shell_NotifyIconW(NIM_DELETE, &d);
    }
}

pub fn installed() -> bool { *TRAY_HWND.lock().unwrap() != 0 }

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            match lp.0 as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => post(UserEvent::Show),
                WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        // Back from sleep (PBT_APMRESUMEAUTOMATIC): connections from before are dead.
        WM_POWERBROADCAST if wp.0 == 0x12 => {
            post(UserEvent::Wake);
            LRESULT(1)
        }
        WM_SHOW_FROM_OTHER => {
            post(UserEvent::Show);
            LRESULT(0)
        }
        m if Some(&m) == TASKBAR_CREATED.get() => {
            // Explorer restarted: the icon went with it.
            add_icon(hwnd);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn menu(hwnd: HWND) {
    let Ok(m) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(m, MF_STRING, ID_OPEN, w!("Open eufyX"));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(m, MF_STRING, ID_QUIT, w!("Quit"));
    let _ = SetMenuDefaultItem(m, ID_OPEN as u32, 0);
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    // (Without this the menu doesn't close when clicking elsewhere.)
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, hwnd, None);
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(m);
    match cmd.0 as usize {
        ID_OPEN => post(UserEvent::Show),
        ID_QUIT => post(UserEvent::Quit),
        _ => {}
    }
}

// ---- registry ---------------------------------------------------------------------------------------------

fn set_string(key: &HSTRING, name: Option<&str>, value: &str) -> bool {
    unsafe {
        let mut h = HKEY::default();
        if RegCreateKeyExW(HKEY_CURRENT_USER, key, None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut h, None).is_err() {
            return false;
        }
        let data: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
        let n = name.map(HSTRING::from);
        let ok = RegSetValueExW(h, n.as_ref().map(|s| PCWSTR(s.as_ptr())).unwrap_or(PCWSTR::null()), None, REG_SZ, Some(bytes)).is_ok();
        let _ = RegCloseKey(h);
        ok
    }
}

/// "Start with Windows": the HKCU Run entry (the app starts hidden in the tray), or none.
pub fn set_autostart(on: bool) {
    if on {
        let Ok(exe) = std::env::current_exe() else { return };
        set_string(&HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Run"), Some("eufyX"), &format!("\"{}\" --tray", exe.display()));
    } else {
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
        }
    }
}

/// The app's identity for toasts: an AppUserModelID with its name and icon (an unpackaged app has no other), used
/// by this process too.
pub fn register_app_id() {
    let icon = crate::store::local_dir().join("eufyx.png");
    if !icon.exists() {
        if let Some(png) = largest_png(include_bytes!("../assets/eufyx.ico")) {
            let _ = crate::store::write_atomic(&icon, png);
        }
    }
    let key = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{AUMID}"));
    set_string(&key, Some("DisplayName"), "eufyX");
    set_string(&key, Some("IconUri"), &icon.display().to_string());
    set_string(&key, Some("IconBackgroundColor"), "0");
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(AUMID));
    }
}

/// The biggest PNG image in an .ico file.
fn largest_png(ico: &[u8]) -> Option<&[u8]> {
    let n = u16::from_le_bytes([*ico.get(4)?, *ico.get(5)?]) as usize;
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..n {
        let e = ico.get(6 + 16 * i..22 + 16 * i)?;
        let w = if e[0] == 0 { 256 } else { e[0] as u32 };
        let size = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        let img = ico.get(off..off + size)?;
        if img.starts_with(b"\x89PNG") && best.map(|b| w > b.0).unwrap_or(true) {
            best = Some((w, img));
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_png() {
        let p = super::largest_png(include_bytes!("../assets/eufyx.ico")).unwrap();
        assert!(p.starts_with(b"\x89PNG"));
        assert!(p.len() > 5000);
    }
}
