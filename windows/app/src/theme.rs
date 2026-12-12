//! The Android app's palette and type (ui/Theme.kt), as egui style.

use std::sync::Arc;

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals};

pub const BG: Color32 = Color32::from_rgb(0x0C, 0x0E, 0x12);
pub const PANEL: Color32 = Color32::from_rgb(0x15, 0x18, 0x1E);
pub const PANEL2: Color32 = Color32::from_rgb(0x20, 0x24, 0x2D);
pub const LINE: Color32 = Color32::from_rgb(0x22, 0x27, 0x31);
pub const TEXT: Color32 = Color32::from_rgb(0xE7, 0xE9, 0xEE);
pub const MUTED: Color32 = Color32::from_rgb(0x8A, 0x92, 0xA3);
pub const ACCENT: Color32 = Color32::from_rgb(0x4F, 0x8C, 0xFF);
pub const OK: Color32 = Color32::from_rgb(0x2F, 0xBF, 0x71);
pub const BAD: Color32 = Color32::from_rgb(0xE5, 0x53, 0x4B);
pub const WARN: Color32 = Color32::from_rgb(0xD9, 0xA3, 0x3A);
pub const PERSON: Color32 = Color32::from_rgb(0x4F, 0x8C, 0xFF);
pub const VEHICLE: Color32 = Color32::from_rgb(0xA7, 0x8B, 0xFA);
pub const PET: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
pub const MOTION: Color32 = Color32::from_rgb(0x8A, 0x92, 0xA3);

pub fn apply(ctx: &egui::Context) {
    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = PANEL2;
    v.faint_bg_color = PANEL;
    v.override_text_color = Some(TEXT);
    v.window_stroke = Stroke::new(1.0, LINE);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.inactive.bg_fill = PANEL2;
    v.widgets.inactive.weak_bg_fill = PANEL2;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x2A, 0x2F, 0x3A);
    v.widgets.active.weak_bg_fill = ACCENT;
    v.selection.bg_fill = ACCENT;
    // A steady text cursor: a blinking one would redraw the window twice a second while idle.
    v.text_cursor.blink = false;
    let r = CornerRadius::same(10);
    v.widgets.inactive.corner_radius = r;
    v.widgets.hovered.corner_radius = r;
    v.widgets.active.corner_radius = r;
    v.window_corner_radius = CornerRadius::same(14);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(10.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
    });
    // The system's own faces when present, for native-looking text: Segoe UI on Windows, San Francisco on macOS.
    let mut fonts = egui::FontDefinitions::default();
    let mut files: Vec<(&str, Arc<Vec<u8>>)> = Vec::new();
    for (name, path, weight) in SYSTEM_FONTS {
        let bytes = match files.iter().find(|f| f.0 == path) {
            Some(f) => f.1.clone(),
            None => match std::fs::read(path) {
                Ok(b) => {
                    files.push((path, Arc::new(b)));
                    files.last().unwrap().1.clone()
                }
                Err(_) => continue,
            },
        };
        let mut data = egui::FontData::from_blob(bytes, 0);
        if let Some(w) = weight {
            data.tweak.coords = egui::epaint::text::VariationCoords::new([("wght", w)]);
        }
        fonts.font_data.insert(name.into(), data.into());
    }
    if fonts.font_data.contains_key("ui") {
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "ui".into());
    }
    // Monospace (raw values, ids): Consolas / SF Mono, then the UI face for anything it lacks. Without a face of its
    // own that family drew every character as a box.
    let mono = fonts.families.entry(FontFamily::Monospace).or_default();
    for (i, f) in ["mono", "ui"].into_iter().filter(|f| fonts.font_data.contains_key(*f)).enumerate() {
        mono.insert(i, f.into());
    }
    if fonts.font_data.contains_key("ui-semibold") {
        fonts.families.insert(FontFamily::Name("semibold".into()), vec!["ui-semibold".into(), "ui".into()]);
    } else {
        fonts.families.insert(FontFamily::Name("semibold".into()), fonts.families[&FontFamily::Proportional].clone());
    }
    ctx.set_fonts(fonts);
}

/// The system's faces: (name, file, weight for a variable font).
#[cfg(windows)]
const SYSTEM_FONTS: [(&str, &str, Option<f32>); 3] =
    [("ui", r"C:\Windows\Fonts\segoeui.ttf", None), ("ui-semibold", r"C:\Windows\Fonts\seguisb.ttf", None), ("mono", r"C:\Windows\Fonts\consola.ttf", None)];
#[cfg(target_os = "macos")]
const SYSTEM_FONTS: [(&str, &str, Option<f32>); 3] = [
    ("ui", "/System/Library/Fonts/SFNS.ttf", None),
    ("ui-semibold", "/System/Library/Fonts/SFNS.ttf", Some(590.0)),
    ("mono", "/System/Library/Fonts/SFNSMono.ttf", None),
];

/// The semibold face (titles).
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
