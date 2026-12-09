//! Country flags. Windows' emoji font has no flags (regional-indicator pairs show as letters), so they come from one
//! sprite sheet built into the exe: assets/flags.png, rendered from flag-icons 7.7.0 (MIT, assets/flags.LICENSE.txt).

use egui::{Color32, Id, Pos2, Rect, Stroke, StrokeKind, TextureHandle, Ui, Vec2};

const SHEET: &[u8] = include_bytes!("../assets/flags.png");
/// The sheet's flags, in order: 16 per row, each in a 52×40 cell with the 48×36 flag at (2, 2).
const ORDER: &str = "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW";
const COLS: usize = 16;
const CELL: Vec2 = Vec2::new(52.0, 40.0);
const FLAG: Vec2 = Vec2::new(48.0, 36.0);
const PAD: f32 = 2.0;

fn sheet(ui: &Ui) -> Option<TextureHandle> {
    let id = Id::unique("flag-sheet");
    if let Some(t) = ui.ctx().data(|d| d.get_temp::<Option<TextureHandle>>(id)) {
        return t;
    }
    let tex = crate::jpeg::decode_any(SHEET).map(|img| ui.ctx().load_texture("flags", img, egui::TextureOptions::LINEAR));
    ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// Paint `code`'s flag (4:3) centred in `r`. False, and nothing painted, for a code without one.
pub fn paint(ui: &Ui, code: &str, r: Rect) -> bool {
    let Some(i) = ORDER.split(' ').position(|c| c.eq_ignore_ascii_case(code)) else { return false };
    let Some(tex) = sheet(ui) else { return false };
    let [w, h] = tex.resolution();
    let size = Vec2::new(w as f32, h as f32);
    let min = Pos2::new((i % COLS) as f32 * CELL.x + PAD, (i / COLS) as f32 * CELL.y + PAD);
    let uv = Rect::from_min_size(Pos2::new(min.x / size.x, min.y / size.y), FLAG / size);
    let s = (r.width() / 4.0).min(r.height() / 3.0);
    let dr = Rect::from_center_size(r.center(), Vec2::new(4.0 * s, 3.0 * s));
    ui.painter().image(tex.id(), dr, uv, Color32::WHITE);
    // A hairline so white and pale flags keep their edge on the dark theme.
    ui.painter().rect_stroke(dr, 1, Stroke::new(1.0, Color32::from_white_alpha(0x1C)), StrokeKind::Inside);
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_country_has_a_flag() {
        for (c, _) in crate::countries::all() {
            assert!(super::ORDER.split(' ').any(|o| o == c), "no flag for {c}");
        }
        assert_eq!(super::ORDER.split(' ').count(), 250);
    }
}
