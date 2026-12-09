//! The window frame, through DWM (Windows 11; older Windows ignores what it doesn't know): the title bar and border
//! coloured like the app, so the frame and the app read as one surface, with rounded corners.

use egui::Color32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};

const CORNER_PREFERENCE: i32 = 33; // DWMWCP_ROUND = 2
const BORDER_COLOR: i32 = 34;
const CAPTION_COLOR: i32 = 35;
const TEXT_COLOR: i32 = 36;

pub fn apply(hwnd: HWND) {
    let set = |attr: i32, v: u32| unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(attr), &v as *const u32 as *const _, 4);
    };
    let colorref = |c: Color32| c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16;
    set(CAPTION_COLOR, colorref(crate::theme::BG));
    set(BORDER_COLOR, colorref(crate::theme::LINE));
    set(TEXT_COLOR, colorref(crate::theme::TEXT));
    set(CORNER_PREFERENCE, 2);
}
