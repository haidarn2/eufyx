//! A modal confirm dialog: the page dimmed behind, a card with a title, a line of text, Cancel and the action. A
//! deliberate action (unlocking a door) can ask for the action button to be pressed and held.

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Ui, Vec2};

use crate::theme::*;
use crate::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Open,
    Cancel,
    Confirm,
}

/// How long the action button must be held when `hold` is asked for.
pub const HOLD_SECS: f64 = 1.5;

/// Draw the dialog (call every frame while it's open). `danger`: the action button in red. `hold`: press and hold the
/// action button to confirm. Esc or a click outside cancels.
pub fn confirm(ui: &Ui, id: Id, title: &str, body: &str, action: &str, danger: bool, hold: bool) -> Answer {
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let mut answer = Answer::Open;
    egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(screen.min).show(&ctx, |ui| {
        let (full, bg) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(full, 0, black(0xA0));
        let w = (full.width() - 32.0).clamp(200.0, 400.0);
        let galley = ui.painter().layout(body.to_string(), font(14.0), MUTED, w - 40.0);
        let h = 24.0 + 26.0 + 10.0 + galley.size().y + 24.0 + 44.0 + 20.0;
        let card = Rect::from_center_size(full.center(), Vec2::new(w, h));
        let on_card = ui.interact(card, id.with("card"), Sense::click());
        ui.painter().rect_filled(card, 16, PANEL);
        ui.painter().rect_stroke(card, 16, egui::Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        text(ui, Pos2::new(card.left() + 20.0, card.top() + 24.0 + 13.0), Align2::LEFT_CENTER, title, bold(17.0), TEXT);
        ui.painter().galley(Pos2::new(card.left() + 20.0, card.top() + 24.0 + 26.0 + 10.0), galley, MUTED);
        let by = card.bottom() - 20.0 - 44.0;
        let bw = (w - 40.0 - 12.0) / 2.0;
        let cancel = Rect::from_min_size(Pos2::new(card.left() + 20.0, by), Vec2::new(bw, 44.0));
        let act = Rect::from_min_size(Pos2::new(cancel.right() + 12.0, by), Vec2::new(bw, 44.0));
        let c = click(ui, cancel, id.with("cancel"));
        ui.painter().rect_filled(cancel, 12, if c.hovered() { PANEL2 } else { Color32::from_rgb(0x1A, 0x1E, 0x25) });
        text(ui, cancel.center(), Align2::CENTER_CENTER, "Cancel", bold(14.0), TEXT);
        let colour = if danger { BAD } else { ACCENT };
        let a = ui.interact(act, id.with("act"), Sense::click_and_drag());
        if a.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        ui.painter().rect_filled(act, 12, if a.hovered() { colour } else { alpha(colour, 0.85) });
        if hold {
            let key = id.with("held-since");
            let now = ui.input(|i| i.time);
            if a.is_pointer_button_down_on() {
                let since = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(key, || now));
                let f = ((now - since) / HOLD_SECS).clamp(0.0, 1.0) as f32;
                let fill = Rect::from_min_size(act.min, Vec2::new(act.width() * f, act.height()));
                ui.painter().rect_filled(fill, 12, white(0x55));
                ctx.request_repaint();
                if f >= 1.0 {
                    answer = Answer::Confirm;
                    ctx.data_mut(|d| d.remove::<f64>(key));
                }
            } else {
                ctx.data_mut(|d| d.remove::<f64>(key));
            }
            text(ui, act.center(), Align2::CENTER_CENTER, format!("Hold to {}", action.to_lowercase()), bold(14.0), Color32::WHITE);
        } else {
            text(ui, act.center(), Align2::CENTER_CENTER, action, bold(14.0), Color32::WHITE);
            if a.clicked() {
                answer = Answer::Confirm;
            }
        }
        if c.clicked() || (bg.clicked() && !on_card.hovered()) || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            answer = Answer::Cancel;
        }
    });
    answer
}

/// A short status line in a pill (a result, an error), centred at `center`.
pub fn toast(ui: &Ui, center: Pos2, s: &str, color: Color32, max_w: f32) {
    let w = text_width(ui, s, font(13.0)).min(max_w - 24.0) + 24.0;
    let r = Rect::from_center_size(center, Vec2::new(w, 32.0));
    ui.painter().rect_filled(r, 10, PANEL2);
    text_clipped(ui, r.center(), Align2::CENTER_CENTER, s, font(13.0), color, w - 24.0);
}
