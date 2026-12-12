//! The window frame on macOS: the title bar coloured like the app (transparent, over the window's background), so
//! the frame and the app read as one surface, as on Windows 11.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSColor, NSView, NSWindow, NSWindowDidExitFullScreenNotification, NSWindowStyleMask};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
    // SAFETY: winit's view, used on the main thread (we're in its event handler).
    let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
    view.window()
}

pub fn style(window: &Window) {
    let Some(w) = ns_window(window) else { return };
    let [r, g, b, _] = crate::theme::BG.to_normalized_gamma_f32();
    w.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(r as f64, g as f64, b as f64, 1.0)));
}

/// Hide a window that may be in full screen: leaving full screen is animated, and a window ordered out during it can
/// leave an empty full-screen Space behind, so it is hidden once macOS says it has left. Plain windows hide at once.
pub fn hide(window: &Window) {
    let Some(w) = ns_window(window) else {
        window.set_visible(false);
        return;
    };
    if !w.styleMask().contains(NSWindowStyleMask::FullScreen) {
        window.set_visible(false);
        return;
    }
    let center = NSNotificationCenter::defaultCenter();
    let token: Rc<RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>>> = Rc::default();
    let block = {
        let (w, token, center) = (w.clone(), token.clone(), center.clone());
        RcBlock::new(move |_n: NonNull<NSNotification>| {
            w.orderOut(None);
            // (Once: the observer goes as soon as it has run.)
            if let Some(t) = token.borrow_mut().take() {
                unsafe { center.removeObserver(t.as_ref()) };
            }
        })
    };
    let t = unsafe { center.addObserverForName_object_queue_usingBlock(Some(NSWindowDidExitFullScreenNotification), Some(&w), None, &block) };
    *token.borrow_mut() = Some(t);
    window.set_fullscreen(None);
}
