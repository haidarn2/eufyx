//! eufy's own product pictures (from its app), by model code: PNGs built into the exe, decoded by Windows (WIC) at
//! about the size they're shown (once per size) and kept as textures.

use egui::{Color32, Id, Pos2, Rect, TextureHandle, Ui};

const PICS: &[(&str, &[u8])] = &[
    ("T8030", include_bytes!("../assets/devices/T8030.png")), // HomeBase 3
    ("T8160", include_bytes!("../assets/devices/T8160.png")), // eufyCam 3
    ("T8172", include_bytes!("../assets/devices/T8172.png")), // eufyCam S4
    ("T8506", include_bytes!("../assets/devices/T8506.png")), // Smart Lock C220
    ("T8600", include_bytes!("../assets/devices/T8600.png")), // eufyCam Professional Solo
];

/// The picture for a model code: exact match, else its first five characters.
fn find(model: &str) -> Option<&'static (&'static str, &'static [u8])> {
    let m = model.trim().to_ascii_uppercase();
    PICS.iter().find(|(k, _)| *k == m).or_else(|| m.get(..5).and_then(|p| PICS.iter().find(|(k, _)| *k == p)))
}

/// Whether there's a product picture for this model.
pub fn has(model: &str) -> bool { find(model).is_some() }

/// The picture as a texture about `px` pixels wide (never upscaled).
fn texture(ui: &Ui, code: &'static str, bytes: &'static [u8], px: u32) -> Option<TextureHandle> {
    let id = Id::unique(("device-pic", code, px));
    if let Some(t) = ui.ctx().data(|d| d.get_temp::<Option<TextureHandle>>(id)) {
        return t;
    }
    let tex = crate::jpeg::decode(bytes, px, crate::jpeg::Keep::Whole).map(|img| ui.ctx().load_texture(format!("device-{code}-{px}"), img, egui::TextureOptions::LINEAR));
    ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// Paint the model's product picture fitted into `r` (no box behind it). False, and nothing painted, when there's none.
pub fn paint(ui: &Ui, model: &str, r: Rect) -> bool {
    let Some(&(code, bytes)) = find(model) else { return false };
    let px = (r.width().max(r.height()) * ui.ctx().pixels_per_point()).ceil().max(16.0) as u32;
    let Some(tex) = texture(ui, code, bytes, px) else { return false };
    let [w, h] = tex.resolution();
    let s = (r.width() / w.max(1) as f32).min(r.height() / h.max(1) as f32);
    let dr = Rect::from_center_size(r.center(), egui::vec2(w as f32 * s, h as f32 * s));
    ui.painter().image(tex.id(), dr, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    true
}
